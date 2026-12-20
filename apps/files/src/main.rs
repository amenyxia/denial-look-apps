//! Files for Linux phones: a browser for local folders, mounted shares and
//! the trash, drawn with GPUI and Denial's mobile materials.

mod config;
mod icons;
mod launcher;
mod portal;
mod thumbs;
mod vfs;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use config::{SavedMount, Settings, SortKey, ViewMode};
use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::{INSET, Look, Spring, Tween, ease_out_cubic, motion, springs};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{
    Icon, Item, Segment, backing, control_fill, glass_group, glass_island, grid_row, grid_rows,
    icon, island, island_list, island_run, keep_count, list_state, modal_layer, modal_sheet, say,
    solid,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, DispatchPhase, Div, ElementId, Entity, Focusable,
    Font, FontWeight, Hsla, KeyBinding, ListState, ObjectFit, Point, Render, ScrollHandle,
    SharedString, Stateful, Subscription, TitlebarOptions, TouchDragEvent, TouchPhase, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, canvas, div, img, prelude::*,
    px, relative, size,
};
use gpui_platform::application;
use vfs::{Entry, Location, MountSpec};

use crate::icons::AppIcon;

const PAD: f32 = 14.0;
/// The bottom group's height.
/// Keeps the bottom group out of the shell's gesture region, where taps
/// go to the shell.
const BAR_LIFT: f32 = 80.0;
const GRID_GAP: f32 = 10.0;
/// A finger rests this long before the hold starts to fill in, so a quick
/// tap never starts the selection animation.
const HOLD_DELAY: f32 = 0.3;
/// From touch-down to selection.
const HOLD_TOTAL: f32 = 0.65;

actions!(files, [Back]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickMode {
    Copy,
    Move,
}

impl PickMode {
    fn verb(self) -> &'static str {
        match self {
            PickMode::Copy => "Copy",
            PickMode::Move => "Move",
        }
    }
}

/// Choosing where something goes: the browser itself becomes the picker,
/// with a banner and one button to confirm.
struct Pick {
    mode: PickMode,
    sources: Vec<Entry>,
    from: Location,
    history: Vec<Location>,
    at: usize,
}

#[derive(Clone)]
struct Clipboard {
    entries: Vec<Entry>,
    cut: bool,
}

/// One combo box or check box the portal caller asked to show with the
/// picker, and the option currently chosen.
#[derive(Clone)]
struct PortalChoice {
    spec: portal::ChoiceSpec,
    selected: String,
}

/// The picker state of a window answering one FileChooser portal request.
struct PortalState {
    kind: portal::Kind,
    title: String,
    options: portal::Options,
    reply: portal::PickerReply,
    /// Fires when the caller closes its portal request.
    closed: async_channel::Receiver<()>,
    /// Which entry in `options.filters` is active; `None` means the filter
    /// is either unconditional or absent.
    filter_index: Option<usize>,
    /// The filter currently applied.
    filter: Option<portal::Filter>,
    choices: Vec<PortalChoice>,
    /// The filename field shown by SaveFile.
    name_input: Option<Entity<TextInput>>,
}

#[derive(Clone)]
enum Sheet {
    Menu,
    Sort,
    Preferences,
    NewFolder,
    Rename(Entry),
    Properties(Entry),
    Share,
    OpenWith {
        entry: Entry,
        handlers: launcher::Handlers,
    },
    ConfirmDelete {
        entries: Vec<Entry>,
        permanent: bool,
    },
    Location,
    PortalOptions,
}

impl Sheet {
    fn id(&self) -> &'static str {
        match self {
            Sheet::Menu => "menu-sheet",
            Sheet::Sort => "sort-sheet",
            Sheet::Preferences => "prefs-sheet",
            Sheet::NewFolder => "new-folder-sheet",
            Sheet::Rename(_) => "rename-sheet",
            Sheet::Properties(_) => "properties-sheet",
            Sheet::Share => "share-sheet",
            Sheet::OpenWith { .. } => "openwith-sheet",
            Sheet::ConfirmDelete { .. } => "delete-sheet",
            Sheet::Location => "location-sheet",
            Sheet::PortalOptions => "portal-options-sheet",
        }
    }
}

#[derive(Clone)]
struct ShareForm {
    kind: usize,
    address: Entity<TextInput>,
    user: Entity<TextInput>,
    password: Entity<TextInput>,
    anonymous: bool,
    remember: bool,
}

#[derive(Clone, Copy)]
enum Glyph {
    App(AppIcon),
    Builtin(Icon),
}

/// What letting go after a hold does to the selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HoldMode {
    Normal,
    PortalFileSingle,
    PortalFileMulti,
    PortalDirectory,
    Ignore,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Code,
    Text,
    Other,
}

pub struct FilesApp {
    look: Look,
    font: Font,
    focus_handle: gpui::FocusHandle,
    status_top: f32,

    settings: Settings,
    location: Location,
    history: Vec<Location>,
    history_at: usize,

    entries: Vec<Entry>,
    visible: Vec<Entry>,
    listing: bool,
    error: Option<String>,
    generation: u64,

    notice: Option<(SharedString, Instant)>,
    busy: Option<SharedString>,

    filter: String,
    search_open: bool,
    search: Option<Entity<TextInput>>,
    search_tick: u64,

    selection: BTreeSet<String>,
    selecting: bool,
    clipboard: Option<Clipboard>,
    /// The row under a finger, and when it went down: holding it selects.
    press: Option<(String, Instant)>,
    /// The row a hold already selected: its click is not an open.
    suppressed: Option<String>,
    /// Where each row was painted this frame, to know what a touch is on.
    row_bounds: Rc<RefCell<HashMap<String, Bounds<gpui::Pixels>>>>,
    /// Select mode arriving or leaving, for its little rise.
    select_spring: Spring,
    selection_shown: bool,
    /// Folder content settling in after a tap into a folder.
    page_spring: Spring,
    /// Which way the last folder came in: from the right or the left.
    nav_dir: f32,
    /// When the current folder started arriving, to replay a slow load.
    nav_started: Option<Instant>,
    /// The first folder is simply there; later ones slide in.
    booted: bool,

    sheet: Option<Sheet>,
    overlay: Option<Tween>,
    closing: Option<Tween>,
    input: Option<Entity<TextInput>>,
    input_sub: Option<Subscription>,
    share: Option<ShareForm>,

    pick: Option<Pick>,
    portal: Option<PortalState>,
    list: ListState,
    page_scroll: ScrollHandle,
    thumbs: HashMap<String, PathBuf>,
    thumbs_tick: u64,

    _subscriptions: Vec<Subscription>,
}

impl Focusable for FilesApp {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

impl FilesApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, initial: Option<String>) -> Self {
        Self::build(window, cx, initial, None)
    }

    /// A window that answers one FileChooser portal request.
    pub fn new_portal(
        window: &mut Window,
        cx: &mut Context<Self>,
        request: portal::PortalRequest,
    ) -> Self {
        Self::build(window, cx, None, Some(request))
    }

    fn build(
        window: &mut Window,
        cx: &mut Context<Self>,
        initial: Option<String>,
        request: Option<portal::PortalRequest>,
    ) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        let mut subscriptions: Vec<Subscription> = insets.into_iter().collect();
        let settings = Settings::load();
        let scale = settings.scale.clamp(0.8, 1.4);
        let mut portal_dir = None;
        let portal = request.map(|request| {
            let portal::PortalRequest {
                kind,
                title,
                options,
                reply,
                closed,
            } = request;
            let mut filter_index = None;
            let mut filter = None;
            if !options.filters.is_empty() {
                let wanted = options.current_filter.as_ref();
                let exact = wanted.and_then(|current| {
                    options
                        .filters
                        .iter()
                        .position(|f| f.name == current.name && f.rules == current.rules)
                });
                let by_name = wanted.and_then(|current| {
                    options
                        .filters
                        .iter()
                        .position(|f| f.name == current.name)
                });
                let index = exact.or(by_name).unwrap_or(0);
                filter_index = Some(index);
                filter = options.filters.get(index).cloned();
            } else if let Some(current) = &options.current_filter {
                filter = Some(current.clone());
            }
            let mut choices = Vec::new();
            for spec in &options.choices {
                let selected = if spec.options.is_empty() {
                    if spec.initial == "true" || spec.initial == "false" {
                        spec.initial.clone()
                    } else {
                        "false".to_owned()
                    }
                } else if spec.options.iter().any(|(id, _)| id == &spec.initial) {
                    spec.initial.clone()
                } else {
                    spec.options
                        .first()
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default()
                };
                choices.push(PortalChoice {
                    spec: spec.clone(),
                    selected,
                });
            }
            let name_input = if kind == portal::Kind::SaveFile {
                let input = cx.new(|cx| TextInput::new("File name", &look, 1, cx));
                let text_size = 16.0 * scale;
                input.update(cx, |input, cx| input.set_text_size(text_size, cx));
                let name = portal_save_name(&options, filter.as_ref());
                if !name.is_empty() {
                    input.update(cx, |input, cx| input.set_text(name, cx));
                }
                let sub = cx.subscribe_in(
                    &input,
                    window,
                    |this, _input, _: &Submitted, window, cx| {
                        if this.portal.is_some() {
                            this.confirm_portal(window, cx);
                        }
                    },
                );
                subscriptions.push(sub);
                Some(input)
            } else {
                None
            };
            portal_dir = Some(portal_start_dir(&kind, &options));
            PortalState {
                kind,
                title,
                options,
                reply,
                closed,
                filter_index,
                filter,
                choices,
                name_input,
            }
        });

        let location = if portal.is_some() {
            Location::Path(portal_dir.unwrap_or_else(portal_home))
        } else {
            initial
                .as_deref()
                .map(Location::from_arg)
                .or_else(|| settings.last_location.as_deref().map(Location::from_arg))
                .unwrap_or_else(|| Location::Path(portal_home()))
        };

        let select_spring = look.spring(springs::SNAPPY, 0.0);
        let page_spring = look.spring(springs::GENTLE, 1.0);
        let mut view = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            status_top,
            settings,
            location: Location::Path(PathBuf::from("/")),
            history: Vec::new(),
            history_at: 0,
            entries: Vec::new(),
            visible: Vec::new(),
            listing: false,
            error: None,
            generation: 0,
            notice: None,
            busy: None,
            filter: String::new(),
            search_open: false,
            search: None,
            search_tick: 0,
            selection: BTreeSet::new(),
            selecting: false,
            clipboard: None,
            press: None,
            suppressed: None,
            row_bounds: Rc::new(RefCell::new(HashMap::new())),
            select_spring,
            selection_shown: false,
            page_spring,
            nav_dir: 1.0,
            nav_started: None,
            booted: false,
            sheet: None,
            overlay: None,
            closing: None,
            input: None,
            input_sub: None,
            share: None,
            pick: None,
            portal,
            list: list_state(0),
            page_scroll: ScrollHandle::new(),
            thumbs: HashMap::new(),
            thumbs_tick: 0,
            _subscriptions: subscriptions,
        };
        window.focus(&view.focus_handle, cx);
        view.navigate(location, false, cx);
        if view
            .portal
            .as_ref()
            .is_some_and(|portal| portal.name_input.is_some())
        {
            // Focusing while the window is still being built does not wake the
            // on-screen keyboard on Wayland. Wait until the compositor says
            // the window is active, then move focus into the name field.
            let sub = cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.focus_portal_name(window, cx);
                }
            });
            view._subscriptions.push(sub);
            if window.is_window_active() {
                view.focus_portal_name(window, cx);
            }
        }
        if let Some(closed) = view.portal.as_ref().map(|portal| portal.closed.clone()) {
            cx.spawn(async move |this, cx| {
                // Either an explicit Request.Close() or the request object
                // disappearing means the caller no longer wants a dialog.
                let _ = closed.recv().await;
                let _ = this.update_in(cx, |this, window, _| {
                    if this.portal.is_some() {
                        this.cancel_portal(window);
                    }
                });
            })
            .detach();
        }
        view
    }

    // ------------------------------------------------------------ state

    fn ink(&self) -> Hsla {
        solid(self.look.palette.foreground)
    }

    fn secondary(&self) -> Hsla {
        solid(self.look.palette.secondary)
    }

    /// The interface size the user chose.
    fn scale(&self) -> f32 {
        self.settings.scale.clamp(0.8, 1.4)
    }

    fn us(&self, value: f32) -> f32 {
        value * self.scale()
    }

    fn u(&self, value: f32) -> gpui::Pixels {
        px(self.us(value))
    }

    /// Grid columns: fewer when the cells are bigger.
    fn columns(&self) -> usize {
        if self.scale() >= 1.2 { 2 } else { 3 }
    }

    fn bottom_height(&self) -> f32 {
        let normal = self.us(40.0) + 16.0;
        if self.portal.is_some() {
            return normal;
        }
        let selecting = self.us(40.0) * 2.0 + self.us(8.0) + 16.0;
        normal + (selecting - normal) * self.select_scale().clamp(0.0, 1.0)
    }

    /// Select mode's arrival: 0 when it is away, 1 once it settled.
    fn select_scale(&self) -> f32 {
        self.select_spring.value()
    }

    fn set_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.settings.scale = scale.clamp(0.8, 1.4);
        self.settings.save();
        self.refresh_visible();
        self.list.reset(self.list.item_count());
        cx.notify();
    }

    fn accent(&self) -> Hsla {
        solid(self.look.accent)
    }

    fn selection_mode(&self) -> bool {
        if let Some(portal) = &self.portal {
            if portal.kind == portal::Kind::OpenFile && !portal.options.directory {
                // In an open-file picker, files are already pickable: a tap
                // toggles the circle instead of opening the file.
                return true;
            }
        }
        self.selecting || !self.selection.is_empty()
    }

    /// Whether this window is picking files (as opposed to folders or a
    /// save destination), where every file row shows its selector.
    fn portal_file_select(&self) -> bool {
        self.portal.as_ref().is_some_and(|portal| {
            portal.kind == portal::Kind::OpenFile && !portal.options.directory
        })
    }

    fn triple(&self) -> f32 {
        self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP
    }

    fn navigate(&mut self, location: Location, push: bool, cx: &mut Context<Self>) {
        let animate = self.booted;
        self.booted = true;
        if animate {
            let now = Instant::now();
            self.nav_dir = if push { 1.0 } else { -1.0 };
            self.page_spring.jump(0.0);
            self.page_spring.set_target(1.0, now);
            self.nav_started = Some(now);
        } else {
            self.page_spring.jump(1.0);
            self.nav_started = None;
        }
        if push {
            self.history.truncate(self.history_at);
            self.history.push(self.location.clone());
            self.history_at = self.history.len();
        }
        self.location = location;
        self.entries.clear();
        self.visible.clear();
        self.selection.clear();
        self.selecting = false;
        self.filter.clear();
        self.search_open = false;
        self.search = None;
        self.search_tick += 1;
        self.sheet = None;
        self.overlay = None;
        self.closing = None;
        self.input = None;
        self.input_sub = None;
        self.share = None;
        self.press = None;
        self.suppressed = None;
        self.list = list_state(0);
        self.thumbs.clear();
        self.thumbs_tick += 1;
        if self.portal.is_none() {
            self.settings.last_location = Some(match &self.location {
                Location::Path(path) => path.display().to_string(),
                other => other.display(),
            });
            self.settings.save();
        }
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let location = self.location.clone();
        self.listing = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { vfs::list(&location) })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.listing = false;
                match result {
                    Ok(entries) => this.entries = entries,
                    Err(error) => {
                        this.entries.clear();
                        this.error = Some(error);
                    }
                }
                this.refresh_visible();
                if this
                    .nav_started
                    .take()
                    .is_some_and(|started| started.elapsed() > Duration::from_millis(180))
                {
                    // The loading placeholder already settled; give the
                    // folder itself its own entrance.
                    let now = Instant::now();
                    this.page_spring.jump(0.0);
                    this.page_spring.set_target(1.0, now);
                }
                this.start_thumbs(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn refresh_visible(&mut self) {
        let filter = self.filter.to_lowercase();
        let mut visible: Vec<Entry> = {
            let portal = self.portal.as_ref();
            self.entries
                .iter()
                .filter(|entry| self.settings.show_hidden || !entry.hidden)
                .filter(|entry| filter.is_empty() || entry.name.to_lowercase().contains(&filter))
                .filter(|entry| match portal {
                    Some(portal) => match portal.kind {
                        portal::Kind::OpenFile if portal.options.directory => entry.is_dir,
                        portal::Kind::SaveFiles => entry.is_dir,
                        portal::Kind::OpenFile | portal::Kind::SaveFile => {
                            entry.is_dir
                                || portal
                                    .filter
                                    .as_ref()
                                    .is_none_or(|filter| portal::matches_filter(entry, filter))
                        }
                    },
                    None => true,
                })
                .cloned()
                .collect()
        };
        let sort = self.settings.sort;
        let ascending = self.settings.ascending;
        visible.sort_by(|a, b| {
            if a.is_dir != b.is_dir {
                return b.is_dir.cmp(&a.is_dir);
            }
            let order = match sort {
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Modified => a.modified.cmp(&b.modified),
                SortKey::Kind => a.content_type.cmp(&b.content_type),
            };
            if ascending { order } else { order.reverse() }
        });
        self.visible = visible;
        if self.portal.is_some() {
            let present: BTreeSet<String> =
                self.entries.iter().map(|entry| entry.uri.clone()).collect();
            self.selection.retain(|uri| present.contains(uri));
        }
        let rows = match self.settings.view {
            ViewMode::List => self.visible.len(),
            ViewMode::Grid => grid_rows(self.visible.len(), self.columns()),
        };
        keep_count(&self.list, rows.max(1));
    }

    fn start_thumbs(&mut self, cx: &mut Context<Self>) {
        self.thumbs_tick += 1;
        if !self.settings.thumbnails {
            return;
        }
        let tick = self.thumbs_tick;
        let mut pending = Vec::new();
        for entry in self.visible.iter().take(400) {
            if thumbs::kind(entry).is_none() {
                continue;
            }
            match thumbs::cache_path(entry) {
                Some(path) if path.is_file() => {
                    self.thumbs.insert(entry.uri.clone(), path);
                }
                Some(_) => pending.push(entry.clone()),
                None => {}
            }
        }
        if pending.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for entry in pending {
                let uri = entry.uri.clone();
                let result = cx
                    .background_spawn(async move { thumbs::generate(&entry) })
                    .await;
                let Ok(path) = result else {
                    continue;
                };
                let kept = this.update(cx, |this, cx| {
                    if this.thumbs_tick != tick {
                        return false;
                    }
                    this.thumbs.insert(uri, path);
                    cx.notify();
                    true
                });
                if !matches!(kept, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn flash(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.notice = Some((text.clone(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                if this
                    .notice
                    .as_ref()
                    .is_some_and(|(shown, _)| shown == &text)
                {
                    this.notice = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn focus_portal_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self
            .portal
            .as_ref()
            .and_then(|portal| portal.name_input.clone())
        else {
            return;
        };
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        // The save dialog is a modal text prompt: open the keyboard with it.
        // The first request goes out before the window is mapped, which the
        // compositor ignores, so ask again once the first frame is up.
        window.request_virtual_keyboard();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(input) = this
                    .portal
                    .as_ref()
                    .and_then(|portal| portal.name_input.clone())
                else {
                    return;
                };
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                if focused {
                    window.request_virtual_keyboard();
                }
            });
        })
        .detach();
    }

    fn tap(
        &mut self,
        entry: &Entry,
        _event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.press = None;
        if self.suppressed.as_deref() == Some(entry.uri.as_str()) {
            self.suppressed = None;
            return;
        }
        if let Some((kind, directory, multiple)) = self
            .portal
            .as_ref()
            .map(|portal| (portal.kind, portal.options.directory, portal.options.multiple))
        {
            match kind {
                portal::Kind::OpenFile if !directory => {
                    if entry.is_dir {
                        self.navigate(Location::from_entry(entry), true, cx);
                    } else if self.selection.contains(&entry.uri) {
                        self.selection.remove(&entry.uri);
                        cx.notify();
                    } else {
                        if !multiple {
                            self.selection.clear();
                        }
                        self.selection.insert(entry.uri.clone());
                        cx.notify();
                    }
                    return;
                }
                portal::Kind::OpenFile => {
                    if self.selection_mode() {
                        self.toggle_selected(entry);
                        cx.notify();
                    } else if entry.is_dir {
                        self.navigate(Location::from_entry(entry), true, cx);
                    }
                    return;
                }
                portal::Kind::SaveFile => {
                    if entry.is_dir {
                        self.navigate(Location::from_entry(entry), true, cx);
                    } else if let Some(input) =
                        self.portal.as_ref().and_then(|portal| portal.name_input.clone())
                    {
                        let name = entry.name.clone();
                        input.update(cx, |input, cx| input.set_text(name, cx));
                        let handle = input.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                        window.request_virtual_keyboard();
                        cx.notify();
                    }
                    return;
                }
                portal::Kind::SaveFiles => {
                    if entry.is_dir && !self.selection_mode() {
                        self.navigate(Location::from_entry(entry), true, cx);
                    }
                    return;
                }
            }
        }
        if self.selection_mode() {
            self.toggle_selected(entry);
            cx.notify();
            return;
        }
        if self.pick.is_some() {
            if entry.is_dir {
                self.navigate(Location::from_entry(entry), true, cx);
            }
            return;
        }
        if entry.is_dir {
            self.navigate(Location::from_entry(entry), true, cx);
        } else {
            self.open_file(entry, cx);
        }
    }

    /// Opens a file with its default app; if the kind has no handler (or
    /// it would not start), asks which app to use instead.
    fn open_file(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let entry = entry.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { launcher::open(&entry) })
                .await;
            match result {
                Ok(launcher::OpenResult::Opened) => {}
                Ok(launcher::OpenResult::Choose { entry, handlers }) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.generation == generation && this.sheet.is_none() {
                            this.open_sheet(Sheet::OpenWith { entry, handlers }, window, cx);
                        }
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| this.flash(error, cx));
                }
            }
        })
        .detach();
    }

    /// Shows every app that can open this file, default marked, for a
    /// one-off alternative to the default.
    fn choose_app(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let entry = entry.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let (entry, handlers) = cx
                .background_spawn(async move {
                    let handlers = launcher::resolve(&entry);
                    (entry, handlers)
                })
                .await;
            if handlers.apps.is_empty() && handlers.others.is_empty() {
                let _ = this.update(cx, |this, cx| this.flash("No app can open this file", cx));
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.generation == generation && this.sheet.is_none() {
                    this.open_sheet(Sheet::OpenWith { entry, handlers }, window, cx);
                }
            });
        })
        .detach();
    }

    /// Launches one app from the chooser for this one file.
    fn open_with(&mut self, entry: &Entry, app: &launcher::AppEntry, cx: &mut Context<Self>) {
        let uri = entry.uri.clone();
        let path = app.path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { launcher::launch(&path, &uri) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| this.flash(error, cx));
            }
        })
        .detach();
    }

    /// A finger went down at `position`: remember the row under it and, if it
    /// stays there, select it. The platform's own long press is unreliable on
    /// touch, so the app times the hold itself.
    fn press_at(&mut self, position: Point<gpui::Pixels>, cx: &mut Context<Self>) {
        if self.pick.is_some() || self.sheet.is_some() {
            return;
        }
        let uri = self
            .row_bounds
            .borrow()
            .iter()
            .find(|(_, bounds)| bounds.contains(&position))
            .map(|(uri, _)| uri.clone());
        let Some(uri) = uri else {
            self.press = None;
            return;
        };
        let Some(entry) = self.visible.iter().find(|entry| entry.uri == uri).cloned() else {
            self.press = None;
            return;
        };
        let mode = match &self.portal {
            None => HoldMode::Normal,
            Some(portal) => match portal.kind {
                portal::Kind::OpenFile if !portal.options.directory => {
                    if entry.is_dir {
                        HoldMode::Ignore
                    } else if portal.options.multiple {
                        HoldMode::PortalFileMulti
                    } else {
                        HoldMode::PortalFileSingle
                    }
                }
                portal::Kind::OpenFile => {
                    if entry.is_dir {
                        HoldMode::PortalDirectory
                    } else {
                        HoldMode::Ignore
                    }
                }
                portal::Kind::SaveFile | portal::Kind::SaveFiles => HoldMode::Ignore,
            },
        };
        if mode == HoldMode::Ignore {
            self.press = None;
            return;
        }
        self.press = Some((uri.clone(), Instant::now()));
        self.suppressed = None;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(650))
                .await;
            this.update(cx, |this, cx| {
                if this
                    .press
                    .as_ref()
                    .is_some_and(|(pressed, _)| *pressed == uri)
                    && this.visible.iter().any(|entry| entry.uri == uri)
                {
                    this.press = None;
                    this.suppressed = Some(uri.clone());
                    match mode {
                        HoldMode::Normal => {
                            this.selecting = true;
                            this.selection.insert(uri);
                        }
                        HoldMode::PortalFileSingle => {
                            this.selection.clear();
                            this.selection.insert(uri);
                        }
                        HoldMode::PortalFileMulti => {
                            this.selection.insert(uri);
                        }
                        HoldMode::PortalDirectory => {
                            this.selecting = true;
                            this.selection.insert(uri);
                        }
                        HoldMode::Ignore => {}
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The finger moved: any real movement is a scroll or a drag, not a hold.
    fn press_move(&mut self, start: Point<gpui::Pixels>, position: Point<gpui::Pixels>) {
        let dx = f32::from(position.x - start.x);
        let dy = f32::from(position.y - start.y);
        if (dx * dx + dy * dy).sqrt() > 5.0 {
            self.press = None;
        }
    }

    fn press_end(&mut self) {
        self.press = None;
    }

    /// How far the hold under this row got, 0 to 1, for its fill.
    fn press_progress(&self, entry: &Entry) -> f32 {
        self.press
            .as_ref()
            .filter(|(uri, _)| uri == &entry.uri)
            .map(|(_, started)| {
                let elapsed = started.elapsed().as_secs_f32();
                if elapsed <= HOLD_DELAY {
                    0.0
                } else {
                    ease_out_cubic(
                        ((elapsed - HOLD_DELAY) / (HOLD_TOTAL - HOLD_DELAY)).clamp(0.0, 1.0),
                    )
                }
            })
            .unwrap_or(0.0)
    }

    /// A canvas over the rows that listens to raw touch: down starts a hold,
    /// moving off cancels it, lifting without the hold finishing opens.
    fn press_layer(&self, view: Entity<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let scroll_view = view.clone();
                let lifted = view.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = view.update(cx, |this, cx| match event.phase {
                        TouchPhase::Started => this.press_at(event.position, cx),
                        TouchPhase::Moved => this.press_move(event.start_position, event.position),
                        TouchPhase::Ended | TouchPhase::Cancelled => this.press_end(),
                    });
                });
                // The list scrolling under a still finger ends the hold too.
                window.on_mouse_event(move |_: &gpui::ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = scroll_view.update(cx, |this, _| this.press = None);
                    }
                });
                // And a finger lifting always ends it, even if the touch's own
                // end went to a view that has since been rebuilt.
                window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = lifted.update(cx, |this, _| this.press = None);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn toggle_selected(&mut self, entry: &Entry) {
        if !self.selection.remove(&entry.uri) {
            self.selection.insert(entry.uri.clone());
        }
        self.selecting = true;
    }

    fn selected_entries(&self) -> Vec<Entry> {
        self.entries
            .iter()
            .filter(|entry| self.selection.contains(&entry.uri))
            .cloned()
            .collect()
    }

    fn clear_selection(&mut self) {
        self.selection.clear();
        self.selecting = false;
    }

    // ------------------------------------------------------------ actions

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_some() {
            self.close_sheet(window, cx);
        } else if self.portal.is_some() {
            if self.search_open {
                self.close_search(cx);
            } else if !self.selection.is_empty()
                || (!self.portal_file_select() && self.selecting)
            {
                self.clear_selection();
                cx.notify();
            } else if self.history_at > 0 {
                self.history_at -= 1;
                let location = self.history[self.history_at].clone();
                self.navigate(location, false, cx);
            } else {
                self.cancel_portal(window);
            }
        } else if self.pick.is_some() {
            self.cancel_pick(cx);
        } else if self.search_open {
            self.close_search(cx);
        } else if self.selection_mode() {
            self.clear_selection();
            cx.notify();
        } else if self.history_at > 0 {
            self.history_at -= 1;
            let location = self.history[self.history_at].clone();
            self.navigate(location, false, cx);
        } else {
            window.remove_window();
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.location.parent() {
            self.navigate(parent, true, cx);
        } else {
            self.flash("Already at the top", cx);
        }
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_open {
            return;
        }
        let look = &self.look;
        let input = cx.new(|cx| TextInput::new("Search this folder", look, 1, cx));
        let text_size = 16.0 * self.scale();
        input.update(cx, |input, cx| input.set_text_size(text_size, cx));
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        window.request_virtual_keyboard();
        self.search = Some(input);
        self.search_open = true;
        self.search_tick += 1;
        let tick = self.search_tick;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let keep = this.update(cx, |this, cx| {
                    if this.search_tick != tick || !this.search_open {
                        return false;
                    }
                    let text = this
                        .search
                        .as_ref()
                        .map(|input| input.read(cx).text().to_string())
                        .unwrap_or_default();
                    if text != this.filter {
                        this.filter = text;
                        this.refresh_visible();
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search = None;
        self.search_tick += 1;
        self.filter.clear();
        self.refresh_visible();
        cx.notify();
    }

    fn toggle_view(&mut self, cx: &mut Context<Self>) {
        self.settings.view = match self.settings.view {
            ViewMode::List => ViewMode::Grid,
            ViewMode::Grid => ViewMode::List,
        };
        self.settings.save();
        self.refresh_visible();
        self.list.reset(self.list.item_count());
        cx.notify();
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let entries = self.selected_entries();
        if entries.is_empty() {
            return;
        }
        let count = entries.len();
        self.clipboard = Some(Clipboard {
            entries,
            cut: false,
        });
        self.clear_selection();
        self.flash(format!("Copied {count} item{}", plural(count)), cx);
    }

    fn start_pick(&mut self, mode: PickMode, cx: &mut Context<Self>) {
        let sources = self.selected_entries();
        if sources.is_empty() {
            self.flash("Select something first", cx);
            return;
        }
        self.pick = Some(Pick {
            mode,
            sources,
            from: self.location.clone(),
            history: self.history.clone(),
            at: self.history_at,
        });
        self.clear_selection();
        cx.notify();
    }

    fn cancel_pick(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = self.pick.take() else {
            return;
        };
        self.location = pick.from;
        self.history = pick.history;
        self.history_at = pick.at;
        self.reload(cx);
    }

    fn confirm_pick(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = self.pick.take() else {
            return;
        };
        let label = if pick.mode == PickMode::Move {
            "Moving…"
        } else {
            "Copying…"
        };
        self.transfer(
            pick.sources,
            self.location.clone(),
            pick.mode == PickMode::Move,
            label,
            cx,
        );
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(clipboard) = self.clipboard.clone() else {
            return;
        };
        let label = if clipboard.cut {
            "Moving…"
        } else {
            "Copying…"
        };
        self.transfer(
            clipboard.entries,
            self.location.clone(),
            clipboard.cut,
            label,
            cx,
        );
    }

    fn transfer(
        &mut self,
        sources: Vec<Entry>,
        destination: Location,
        cut: bool,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            return;
        }
        self.busy = Some(label.into());
        cx.notify();
        let target = destination.uri();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if cut {
                        vfs::move_entries(&sources, &target)
                    } else {
                        vfs::copy_entries(&sources, &target)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => {
                        if cut {
                            this.clipboard = None;
                        }
                        this.flash("Done", cx);
                        this.reload(cx);
                    }
                    Err(error) => this.flash(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_operation(
        &mut self,
        label: &'static str,
        operation: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = Some(label.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { operation() }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => {
                        this.flash("Done", cx);
                        this.reload(cx);
                    }
                    Err(error) => this.flash(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn ask_delete(&mut self, permanent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.selected_entries();
        if entries.is_empty() {
            return;
        }
        let permanent = permanent || self.location == Location::Trash;
        self.open_sheet(Sheet::ConfirmDelete { entries, permanent }, window, cx);
    }

    fn delete_entries(&mut self, entries: Vec<Entry>, permanent: bool, cx: &mut Context<Self>) {
        let uris: Vec<String> = entries.iter().map(|entry| entry.uri.clone()).collect();
        self.clear_selection();
        if permanent {
            self.run_operation("Deleting…", move || vfs::remove(&uris), cx);
        } else {
            self.run_operation("Moving to Trash…", move || vfs::trash(&uris), cx);
        }
    }

    fn restore_selected(&mut self, cx: &mut Context<Self>) {
        let entries = self.selected_entries();
        if entries.is_empty() {
            return;
        }
        self.clear_selection();
        self.run_operation(
            "Restoring…",
            move || {
                for entry in &entries {
                    vfs::restore(entry)?;
                }
                Ok(())
            },
            cx,
        );
    }

    fn empty_trash(&mut self, cx: &mut Context<Self>) {
        self.run_operation("Emptying Trash…", vfs::empty_trash, cx);
    }

    fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.selected_entries();
        if entries.len() == 1
            && let Some(entry) = entries.into_iter().next()
        {
            self.open_sheet(Sheet::Rename(entry), window, cx);
        } else {
            self.flash("Select one item to rename", cx);
        }
    }

    fn properties_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.selected_entries();
        if entries.len() == 1
            && let Some(entry) = entries.into_iter().next()
        {
            self.open_sheet(Sheet::Properties(entry), window, cx);
        }
    }

    // ------------------------------------------------------------ sheets

    fn appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.closing {
            1.0 - closing.progress(now)
        } else {
            self.overlay.map_or(1.0, |tween| tween.progress(now))
        }
    }

    fn settle_overlay(&mut self, now: Instant) {
        if self.closing.is_some_and(|tween| !tween.running(now)) {
            self.closing = None;
            self.overlay = None;
            self.sheet = None;
            self.input = None;
            self.input_sub = None;
            self.share = None;
        }
        if self.overlay.is_some_and(|tween| !tween.running(now)) {
            self.overlay = None;
        }
    }

    fn open_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet = Some(sheet.clone());
        self.overlay = Some(self.look.tween(motion::IN));
        self.closing = None;
        self.input = None;
        self.input_sub = None;
        self.share = None;
        match sheet {
            Sheet::NewFolder => {
                self.input = Some(self.text_field("New folder name", "", window, cx));
            }
            Sheet::Rename(entry) => {
                self.input = Some(self.text_field("New name", &entry.name, window, cx));
            }
            Sheet::Location => {
                let text = self.location.display();
                self.input = Some(self.text_field("Path or address", &text, window, cx));
            }
            Sheet::Share => {
                let address = cx.new(|cx| TextInput::new("server/share", &self.look, 1, cx));
                let user = cx.new(|cx| TextInput::new("User (optional)", &self.look, 1, cx));
                let password =
                    cx.new(|cx| TextInput::new("Password (optional)", &self.look, 1, cx));
                password.update(cx, |input, cx| input.set_secret(true, cx));
                let text_size = 16.0 * self.scale();
                for field in [&address, &user, &password] {
                    field.update(cx, |input, cx| input.set_text_size(text_size, cx));
                }
                let handle = address.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                window.request_virtual_keyboard();
                self.share = Some(ShareForm {
                    kind: 0,
                    address,
                    user,
                    password,
                    anonymous: false,
                    remember: false,
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_none() || self.closing.is_some() {
            return;
        }
        self.closing = Some(self.look.tween(motion::OUT));
        self.overlay = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn text_field(
        &mut self,
        placeholder: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new(placeholder, &self.look, 1, cx));
        let text_size = 16.0 * self.scale();
        input.update(cx, |input, cx| input.set_text_size(text_size, cx));
        if !text.is_empty() {
            input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        }
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        window.request_virtual_keyboard();
        self.input_sub = Some(cx.subscribe_in(
            &input,
            window,
            |this, _input, _: &Submitted, window, cx| this.submit_input(window, cx),
        ));
        input
    }

    fn submit_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet.clone() else {
            return;
        };
        let text = self
            .input
            .as_ref()
            .map(|input| input.read(cx).text().trim().to_owned())
            .unwrap_or_default();
        match sheet {
            Sheet::NewFolder => {
                if text.is_empty() {
                    return;
                }
                let parent = self.location.uri();
                self.close_sheet(window, cx);
                self.run_operation("Making folder…", move || vfs::mkdir(&parent, &text), cx);
            }
            Sheet::Rename(entry) => {
                if text.is_empty() {
                    return;
                }
                let uri = entry.uri.clone();
                self.close_sheet(window, cx);
                self.run_operation("Renaming…", move || vfs::rename(&uri, &text), cx);
            }
            Sheet::Location => {
                self.close_sheet(window, cx);
                self.navigate(Location::from_arg(&text), true, cx);
            }
            _ => {}
        }
    }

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
            .gap(self.u(10.0))
            .child(
                div()
                    .flex_1()
                    .text_size(self.u(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(title)),
            )
            .child(
                self.icon_button("sheet-close", Icon::Close, cx, |this, window, cx| {
                    this.close_sheet(window, cx)
                }),
            )
    }

    fn icon_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Icon,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let side = self.u(40.0).min(px(46.0));
        div()
            .id(id)
            .size(side)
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
            .child(icon(glyph, self.u(20.0), self.ink()))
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
            .h(self.u(40.0))
            .flex_none()
            .px(self.u(14.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(self.u(6.0))
            .bg(fill)
            .text_color(ink)
            .text_size(self.u(14.0))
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
        div()
            .id(id)
            .h(self.u(36.0))
            .px(self.u(12.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(self.u(13.0))
            .cursor_pointer()
            .when(selected, |chip| {
                chip.bg(self.accent())
                    .text_color(solid(self.look.on_accent))
            })
            .when(!selected, |chip| {
                chip.bg(control_fill(&self.look)).text_color(self.ink())
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
            .child(say(label))
    }

    fn action_row(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        danger: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = label.into();
        div()
            .id(id)
            .min_h(self.u(TOUCH))
            .px(self.u(10.0))
            .flex()
            .items_center()
            .gap(self.u(12.0))
            .rounded(self.u(10.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .text_size(self.u(15.0))
                    .when(danger, |text| {
                        text.text_color(solid(self.look.palette.error))
                    })
                    .child(say(label)),
            )
    }

    fn toggle_row(
        &self,
        id: &'static str,
        title: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(format!("{id}-row"))
            .min_h(self.u(TOUCH))
            .px(self.u(4.0))
            .flex()
            .items_center()
            .gap(self.u(12.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                flip(this, cx);
                cx.notify();
            }))
            .child(div().flex_1().text_size(self.u(15.0)).child(say(title)))
            .child(self.toggle(on))
    }

    /// The switch itself: a picture of the state. The row around it takes
    /// the touch, so a tap anywhere on the line flips it.
    fn toggle(&self, on: bool) -> Div {
        let (track, knob) = if on {
            (self.accent(), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.secondary())
        };
        div()
            .flex_none()
            .w(self.u(45.0))
            .h(self.u(26.0))
            .p(self.u(3.0))
            .flex()
            .when(on, |toggle| toggle.justify_end())
            .rounded_full()
            .bg(track)
            .child(div().size(self.u(20.0)).rounded_full().bg(knob))
    }

    fn field(&self, input: &Entity<TextInput>) -> Div {
        island_run(&self.look)
            .h(self.u(TOUCH))
            .px(self.u(12.0))
            .flex()
            .items_center()
            .child(input.clone())
    }

    fn labeled_field(&self, label: &'static str, input: &Entity<TextInput>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(self.u(5.0))
            .child(self.caption(label))
            .child(self.field(input))
    }

    fn caption(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(self.u(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.secondary())
            .child(say(text))
    }

    fn sheet_column(&self) -> Div {
        div().flex().flex_col().gap(px(6.))
    }

    fn places(&self) -> Vec<(&'static str, Location, Glyph)> {
        let home = vfs::home().unwrap_or_else(|| PathBuf::from("/"));
        let dir = |name: &str| Location::Path(home.join(name));
        vec![
            (
                "Home",
                Location::Path(home.clone()),
                Glyph::App(AppIcon::Home),
            ),
            ("Documents", dir("Documents"), Glyph::App(AppIcon::Folder)),
            ("Downloads", dir("Downloads"), Glyph::App(AppIcon::Download)),
            ("Pictures", dir("Pictures"), Glyph::Builtin(Icon::Photos)),
            ("Music", dir("Music"), Glyph::Builtin(Icon::Headphones)),
            ("Videos", dir("Videos"), Glyph::App(AppIcon::Video)),
            ("Desktop", dir("Desktop"), Glyph::Builtin(Icon::Computer)),
            ("Trash", Location::Trash, Glyph::Builtin(Icon::Delete)),
            ("Network", Location::Network, Glyph::Builtin(Icon::Network)),
            (
                "Filesystem",
                Location::Path(PathBuf::from("/")),
                Glyph::Builtin(Icon::Storage),
            ),
        ]
    }

    fn glyph(&self, glyph: Glyph, size: f32) -> AnyElement {
        match glyph {
            Glyph::App(app) => icons::icon(app, px(size), self.ink()).into_any_element(),
            Glyph::Builtin(builtin) => icon(builtin, px(size), self.ink()).into_any_element(),
        }
    }

    fn share_uri(&self, kind: usize, address: &str, user: &str) -> Result<String, String> {
        let address = address.trim().trim_start_matches('/');
        if address.is_empty() {
            return Err("Enter a server".to_owned());
        }
        let user = user.trim();
        let uri = match kind {
            0 => {
                if user.is_empty() {
                    format!("smb://{address}")
                } else {
                    format!("smb://{user}@{address}")
                }
            }
            1 => {
                if user.is_empty() {
                    format!("sftp://{address}")
                } else {
                    format!("sftp://{user}@{address}")
                }
            }
            2 => {
                if user.is_empty() {
                    format!("ftp://{address}")
                } else {
                    format!("ftp://{user}@{address}")
                }
            }
            3 => format!("dav://{address}"),
            _ => format!("http://{address}"),
        };
        Ok(uri)
    }

    fn connect_share(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.share.clone() else {
            return;
        };
        let address = form.address.read(cx).text().trim().to_owned();
        let user = form.user.read(cx).text().trim().to_owned();
        let password = form.password.read(cx).text().to_owned();
        let uri = match self.share_uri(form.kind, &address, &user) {
            Ok(uri) => uri,
            Err(error) => {
                self.flash(error, cx);
                return;
            }
        };
        let saved = form.remember.then(|| SavedMount {
            label: address.clone(),
            uri: uri.clone(),
            username: user.clone(),
            password: password.clone(),
        });
        self.connect(
            MountSpec {
                uri: uri.clone(),
                username: user,
                password,
                anonymous: form.anonymous && form.kind == 0,
            },
            uri,
            saved,
            cx,
        );
    }

    fn connect(
        &mut self,
        spec: MountSpec,
        target: String,
        saved: Option<SavedMount>,
        cx: &mut Context<Self>,
    ) {
        self.busy = Some("Connecting…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { vfs::mount(&spec) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => {
                        if let Some(saved) = saved {
                            this.settings
                                .saved_mounts
                                .retain(|mount| mount.uri != saved.uri);
                            this.settings.saved_mounts.push(saved);
                            this.settings.save();
                        }
                        this.navigate(Location::Uri(target), true, cx);
                        this.flash("Connected", cx);
                    }
                    Err(error) => this.flash(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn connect_saved(&mut self, saved: SavedMount, cx: &mut Context<Self>) {
        let spec = MountSpec {
            uri: saved.uri.clone(),
            username: saved.username.clone(),
            password: saved.password.clone(),
            anonymous: false,
        };
        let target = saved.uri.clone();
        self.connect(spec, target, None, cx);
    }

    fn unmount_saved(&mut self, saved: SavedMount, cx: &mut Context<Self>) {
        self.busy = Some("Disconnecting…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let uri = saved.uri.clone();
            let result = cx.background_spawn(async move { vfs::unmount(&uri) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => this.flash("Disconnected", cx),
                    Err(error) => this.flash(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------ pieces

    fn entry_kind(entry: &Entry) -> EntryKind {
        if entry.is_dir {
            return EntryKind::Folder;
        }
        let content = entry.content_type.as_str();
        let ext = entry
            .name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        if content.starts_with("image") || matches!(ext.as_str(), "svg" | "heic" | "jxl") {
            EntryKind::Image
        } else if content.starts_with("video") {
            EntryKind::Video
        } else if content.starts_with("audio") {
            EntryKind::Audio
        } else if content.contains("zip")
            || content.contains("archive")
            || matches!(
                ext.as_str(),
                "zip" | "tar" | "gz" | "xz" | "7z" | "rar" | "zst"
            )
        {
            EntryKind::Archive
        } else if content == "application/pdf"
            || content.contains("document")
            || content.contains("word")
            || content.contains("sheet")
            || content.contains("presentation")
        {
            EntryKind::Document
        } else if content.starts_with("text") {
            if matches!(
                ext.as_str(),
                "rs" | "py"
                    | "js"
                    | "ts"
                    | "c"
                    | "h"
                    | "cpp"
                    | "json"
                    | "toml"
                    | "yaml"
                    | "yml"
                    | "sh"
                    | "css"
                    | "html"
                    | "xml"
            ) {
                EntryKind::Code
            } else {
                EntryKind::Text
            }
        } else {
            EntryKind::Other
        }
    }

    fn entry_icon(&self, entry: &Entry, size: f32) -> AnyElement {
        let color = if entry.is_dir {
            self.accent()
        } else {
            self.secondary()
        };
        match Self::entry_kind(entry) {
            EntryKind::Folder => icons::icon(AppIcon::Folder, px(size), color).into_any_element(),
            EntryKind::Image => icon(Icon::Photos, px(size), color).into_any_element(),
            EntryKind::Video => icons::icon(AppIcon::Video, px(size), color).into_any_element(),
            EntryKind::Audio => icon(Icon::Headphones, px(size), color).into_any_element(),
            EntryKind::Archive => icon(Icon::Archive, px(size), color).into_any_element(),
            EntryKind::Document => {
                icons::icon(AppIcon::Document, px(size), color).into_any_element()
            }
            EntryKind::Code | EntryKind::Text => {
                icon(Icon::Code, px(size), color).into_any_element()
            }
            EntryKind::Other => icons::icon(AppIcon::File, px(size), color).into_any_element(),
        }
    }

    fn entry_art(&self, entry: &Entry, size: f32) -> AnyElement {
        let size = size * self.scale();
        let radius = if size > 48.0 { 12.0 } else { 9.0 };
        match self
            .settings
            .thumbnails
            .then(|| self.thumbs.get(&entry.uri))
            .flatten()
        {
            Some(path) => img(path.clone())
                .object_fit(ObjectFit::Cover)
                .w(px(size))
                .h(px(size))
                .rounded(px(radius))
                .into_any_element(),
            None => div()
                .flex_none()
                .w(px(size))
                .h(px(size))
                .rounded(px(radius))
                .bg(control_fill(&self.look))
                .flex()
                .items_center()
                .justify_center()
                .child(self.entry_icon(entry, size * 0.55))
                .into_any_element(),
        }
    }

    fn grid_art(&self, entry: &Entry) -> AnyElement {
        let card = div()
            .w_full()
            .h(self.u(104.0))
            .rounded(self.u(12.))
            .overflow_hidden()
            .bg(control_fill(&self.look))
            .flex()
            .items_center()
            .justify_center();
        match self
            .settings
            .thumbnails
            .then(|| self.thumbs.get(&entry.uri))
            .flatten()
        {
            Some(path) => card
                .child(img(path.clone()).object_fit(ObjectFit::Cover).size_full())
                .into_any_element(),
            None => card
                .child(self.entry_icon(entry, 44.0 * self.scale()))
                .into_any_element(),
        }
    }

    fn entry_subtitle(&self, entry: &Entry, short: bool) -> String {
        if entry.is_dir {
            return "Folder".to_owned();
        }
        let size = format_size(entry.size);
        if short {
            return size;
        }
        match entry.modified {
            Some(modified) => format!("{size} · {}", format_time(modified)),
            None => size,
        }
    }

    fn checkbox(&self, on: bool) -> Div {
        let scale = motion::APPEAR_FROM
            + (1.0 - motion::APPEAR_FROM) * self.select_scale().clamp(0.0, 1.15);
        div()
            .flex_none()
            .size(self.u(22.0) * scale)
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(on, |check| check.bg(self.accent()))
            .when(!on, |check| {
                check.border(px(1.5)).border_color(self.secondary())
            })
            .when(on, |check| {
                check.child(icon(
                    Icon::Read,
                    self.u(14.0) * scale,
                    solid(self.look.on_accent),
                ))
            })
    }

    fn file_row(&self, entry: &Entry, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.selection.contains(&entry.uri);
        let selecting = self.selection_mode() && !(entry.is_dir && self.portal_file_select());
        let progress = self.press_progress(entry);
        let for_tap = entry.clone();
        let press_fill = control_fill(&self.look);
        let row_map = self.row_bounds.clone();
        let bounds_uri = entry.uri.clone();
        div()
            .id(format!("row:{}", entry.uri))
            .relative()
            .overflow_hidden()
            .h(self.u(62.0))
            .px(self.u(12.))
            .flex()
            .items_center()
            .gap(self.u(12.))
            .cursor_pointer()
            .when(selected, |row| {
                row.bg(denial_look_gpui::color(
                    self.look.accent,
                    0.16 * self.select_scale(),
                ))
            })
            .active(move |row| row.bg(press_fill))
            .on_click(
                cx.listener(move |this, event, window, cx| this.tap(&for_tap, event, window, cx)),
            )
            .when(progress > 0.0, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(relative(progress))
                        .bg(denial_look_gpui::color(self.look.accent, 0.22)),
                )
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        row_map.borrow_mut().insert(bounds_uri.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(self.entry_art(entry, 40.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(self.u(15.0))
                            .truncate()
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(self.u(11.0))
                            .text_color(self.secondary())
                            .truncate()
                            .child(self.entry_subtitle(entry, false)),
                    ),
            )
            .when(selecting, |row| row.child(self.checkbox(selected)))
            .when((!selecting || self.portal.is_some()) && entry.is_dir, |row| {
                row.child(icon(Icon::Chevron, self.u(16.0), self.secondary()))
            })
    }

    fn grid_cell(&self, entry: &Entry, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.selection.contains(&entry.uri);
        let selecting = self.selection_mode() && !(entry.is_dir && self.portal_file_select());
        let progress = self.press_progress(entry);
        let for_tap = entry.clone();
        let row_map = self.row_bounds.clone();
        let bounds_uri = entry.uri.clone();
        div()
            .id(format!("cell:{}", entry.uri))
            .relative()
            .flex()
            .flex_col()
            .gap(self.u(5.0))
            .cursor_pointer()
            .active(move |cell| cell.opacity(0.72))
            .on_click(
                cx.listener(move |this, event, window, cx| this.tap(&for_tap, event, window, cx)),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        row_map.borrow_mut().insert(bounds_uri.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .rounded(px(12.))
                    .when(selected, |card| {
                        card.border(px(2.)).border_color(self.accent())
                    })
                    .child(self.grid_art(entry))
                    .when(progress > 0.0, |card| {
                        card.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(relative(progress))
                                .bg(denial_look_gpui::color(self.look.accent, 0.28)),
                        )
                    })
                    .when(selecting, |card| {
                        card.child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .right(px(6.))
                                .child(self.checkbox(selected)),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(self.u(12.0))
                    .line_clamp(2)
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .text_size(self.u(10.0))
                    .text_color(self.secondary())
                    .truncate()
                    .child(self.entry_subtitle(entry, true)),
            )
    }

    fn grid_row(&mut self, row: usize, cx: &mut Context<Self>) -> Div {
        let columns = self.columns();
        let start = row * columns;
        if start >= self.visible.len() {
            return div();
        }
        let end = (start + columns).min(self.visible.len());
        let entries: Vec<Entry> = self.visible[start..end].to_vec();
        let cells = entries
            .iter()
            .map(|entry| self.grid_cell(entry, cx).into_any_element())
            .collect::<Vec<_>>();
        grid_row(columns, self.us(GRID_GAP), cells)
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> Div {
        let portal_dirs_only = self.portal.as_ref().is_some_and(|portal| {
            (portal.kind == portal::Kind::OpenFile && portal.options.directory)
                || portal.kind == portal::Kind::SaveFiles
        });
        let portal_filtered = self.portal.as_ref().is_some_and(|portal| {
            portal
                .filter
                .as_ref()
                .is_some_and(|filter| !filter.rules.is_empty())
        });
        let (title, detail, action) = if self.listing {
            ("Loading…", "Reading the folder".to_owned(), None)
        } else if let Some(error) = &self.error {
            ("Can't open this folder", error.clone(), Some("Retry"))
        } else if !self.filter.is_empty() {
            (
                "No matches",
                format!("Nothing here is named “{}”.", self.filter),
                None,
            )
        } else if portal_dirs_only {
            (
                "No folders here",
                "Make a new folder to get started.".to_owned(),
                Some("New folder"),
            )
        } else if portal_filtered {
            (
                "No matching files",
                "Nothing here matches this file type.".to_owned(),
                Some("New folder"),
            )
        } else if self.portal.is_some() {
            (
                "No files here",
                "Choose another folder or make a new one.".to_owned(),
                Some("New folder"),
            )
        } else {
            (
                "This folder is empty",
                "Copy something here, or make a new folder.".to_owned(),
                Some("New folder"),
            )
        };
        div()
            .py(self.u(36.0))
            .px(self.u(20.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(self.u(8.0))
            .child(icon(
                if self.error.is_some() {
                    Icon::Alert
                } else {
                    Icon::Archive
                },
                self.u(32.0),
                self.secondary(),
            ))
            .child(
                div()
                    .text_size(self.u(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(title)),
            )
            .child(
                div()
                    .text_size(self.u(13.0))
                    .text_color(self.secondary())
                    .text_center()
                    .child(detail),
            )
            .when_some(action, |card, action| {
                card.child(
                    self.pill("empty-action", action, true, cx, move |this, window, cx| {
                        if action == "Retry" {
                            this.reload(cx);
                        } else {
                            this.open_sheet(Sheet::NewFolder, window, cx);
                        }
                    }),
                )
            })
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let top = self.triple()
            + self.portal_extra_height()
            + if self.search_open {
                self.us(48.0) + ISLAND_GAP
            } else {
                0.0
            };
        let bottom = GESTURE_INSET + INSET + BAR_LIFT + self.bottom_height() + ISLAND_GAP;
        // The list keeps its own viewport between the bars: a List's item
        // hitboxes sit above later siblings, so content must not run under
        // the bottom group or taps there would open rows instead of buttons.
        // New folder content enters on a gentle spring: it slides in from
        // the side it came from, settles up into place and fades up.
        let enter = self.page_spring.value().clamp(0.0, 1.0);
        let pending = 1.0 - enter;
        let dx = self.nav_dir * self.us(30.0) * pending;
        let dy = self.us(10.0) * pending;
        let area = div()
            .absolute()
            .left(px(dx))
            .right(px(-dx))
            .top(px(top + dy))
            .bottom(px(bottom - dy))
            .opacity(0.25 + 0.75 * enter);
        if self.location == Location::Network {
            return area.child(self.network_page(window, cx)).into_any_element();
        }
        self.row_bounds.borrow_mut().clear();
        let view = cx.entity();
        area.child(island_list(
            &self.list,
            &self.look,
            0.0,
            ISLAND_GAP,
            cx,
            |this: &mut Self, ix, _window, cx| {
                if this.visible.is_empty() {
                    return Item::apart(this.empty_state(cx));
                }
                match this.settings.view {
                    ViewMode::List => {
                        let Some(entry) = this.visible.get(ix) else {
                            return Item::None;
                        };
                        let count = this.visible.len();
                        let row = this.file_row(entry, cx);
                        Item::row(Segment::at(ix, count), Some(64.), row)
                    }
                    ViewMode::Grid => Item::apart(this.grid_row(ix, cx)),
                }
            },
        ))
        .child(self.press_layer(view))
        .into_any_element()
    }

    fn network_page(&self, _window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut saved = div().flex().flex_wrap().gap(px(6.));
        if self.settings.saved_mounts.is_empty() {
            saved = saved.child(
                div()
                    .text_size(self.u(13.0))
                    .text_color(self.secondary())
                    .child(say("No saved servers yet.")),
            );
        } else {
            for mount in self.settings.saved_mounts.clone() {
                let open = mount.clone();
                let eject = mount.clone();
                saved = saved
                    .child(self.pill(
                        format!("saved-open:{}", mount.uri),
                        mount.label.clone(),
                        false,
                        cx,
                        move |this, _, cx| this.connect_saved(open.clone(), cx),
                    ))
                    .child(self.pill(
                        format!("saved-eject:{}", mount.uri),
                        "×",
                        false,
                        cx,
                        move |this, _, cx| this.unmount_saved(eject.clone(), cx),
                    ));
            }
        }
        let page = div()
            .id("network-page")
            .size_full()
            .px(px(CONTENT_EDGE))
            .py(px(ISLAND_GAP))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.page_scroll)
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .child(
                island(&self.look)
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(self.u(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(say("Network shares")),
                    )
                    .child(
                        div()
                            .text_size(self.u(13.0))
                            .text_color(self.secondary())
                            .child(say(
                                "Mount an SMB, SFTP, FTP or WebDAV server through the system's GVfs.",
                            )),
                    )
                    .child(saved)
                    .child(div().flex().justify_end().child(self.pill(
                        "network-connect",
                        "Connect to server",
                        true,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::Share, window, cx),
                    ))),
            )
            .child(
                island(&self.look).p(px(4.)).child(
                    div()
                        .id("network-filesystem")
                        .min_h(self.u(TOUCH))
                        .px(self.u(10.0))
                        .flex()
                        .items_center()
                        .gap(self.u(10.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(Location::Path(PathBuf::from("/")), true, cx)
                        }))
                        .child(icon(Icon::Storage, self.u(20.0), self.secondary()))
                        .child(div().flex_1().text_size(self.u(14.0)).child(say("This phone")))
                        .child(icon(Icon::Chevron, self.u(16.0), self.secondary())),
                ),
            );
        page
    }

    // ------------------------------------------------------------ portal picker

    fn portal_name_height(&self) -> f32 {
        if self
            .portal
            .as_ref()
            .is_some_and(|portal| portal.kind == portal::Kind::SaveFile)
        {
            self.us(48.0) + ISLAND_GAP
        } else {
            0.0
        }
    }

    fn portal_has_filters(&self) -> bool {
        self.portal.as_ref().is_some_and(|portal| {
            !portal.options.filters.is_empty() || portal.options.current_filter.is_some()
        })
    }

    fn portal_filters_height(&self) -> f32 {
        if self.portal_has_filters() {
            self.us(48.0) + ISLAND_GAP
        } else {
            0.0
        }
    }

    fn portal_extra_height(&self) -> f32 {
        self.portal_name_height() + self.portal_filters_height()
    }

    fn portal_subtitle(&self) -> String {
        let path = self.location.subtitle();
        let Some(portal) = &self.portal else {
            return path;
        };
        match portal.kind {
            portal::Kind::OpenFile if portal.options.directory => {
                let count = self.selection.len();
                if count > 0 {
                    format!("{count} folder{} selected · {path}", plural(count))
                } else {
                    path
                }
            }
            portal::Kind::OpenFile => {
                let count = self.selection.len();
                if count > 0 {
                    format!("{count} file{} selected · {path}", plural(count))
                } else {
                    path
                }
            }
            portal::Kind::SaveFile => format!("Save in {path}"),
            portal::Kind::SaveFiles => {
                let count = portal.options.files.len();
                if count > 0 {
                    format!("{count} file{} · {path}", plural(count))
                } else {
                    format!("Save in {path}")
                }
            }
        }
    }

    fn portal_accept_label(&self) -> String {
        let Some(portal) = &self.portal else {
            return "Open".to_owned();
        };
        if let Some(label) = &portal.options.accept_label {
            let clean = label.replace('_', "");
            let clean = clean.trim();
            if !clean.is_empty() {
                return clean.to_owned();
            }
        }
        match portal.kind {
            portal::Kind::OpenFile if portal.options.directory => "Select folder".to_owned(),
            portal::Kind::OpenFile => "Open".to_owned(),
            portal::Kind::SaveFile => "Save".to_owned(),
            portal::Kind::SaveFiles => "Save here".to_owned(),
        }
    }

    /// The filename field and filter chips that sit under the top bar.
    fn portal_header_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(portal) = self.portal.as_ref() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        let mut offset = self.triple();
        if portal.kind == portal::Kind::SaveFile
            && let Some(input) = portal.name_input.clone()
        {
            rows.push(
                div()
                    .id("portal-name-row")
                    .absolute()
                    .top(px(offset))
                    .left(px(INSET))
                    .right(px(INSET))
                    .h(px(self.us(48.0)))
                    .child(
                        glass_island(&self.look)
                            .size_full()
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(self.u(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(self.secondary())
                                    .child(say("Name")),
                            )
                            .child(div().flex_1().min_w_0().child(input)),
                    )
                    .into_any_element(),
            );
        }
        offset += self.portal_name_height();
        if self.portal_has_filters() {
            let mut strip = div()
                .id("portal-filters")
                .flex()
                .items_center()
                .gap(px(6.0))
                .overflow_x_scroll()
                .overflow_hidden();
            if !portal.options.filters.is_empty() {
                let chips: Vec<(usize, String, bool)> = portal
                    .options
                    .filters
                    .iter()
                    .enumerate()
                    .map(|(index, filter)| {
                        let label = if filter.name.trim().is_empty() {
                            "Files".to_owned()
                        } else {
                            filter.name.clone()
                        };
                        (index, label, portal.filter_index == Some(index))
                    })
                    .collect();
                for (index, label, selected) in chips {
                    strip = strip.child(self.chip_button(
                        format!("portal-filter:{index}"),
                        label,
                        selected,
                        cx,
                        move |this, cx| this.set_portal_filter(index, cx),
                    ));
                }
            } else if let Some(filter) = &portal.options.current_filter {
                let label = if filter.name.trim().is_empty() {
                    "Files".to_owned()
                } else {
                    filter.name.clone()
                };
                strip = strip.child(self.chip_button(
                    "portal-filter:only",
                    label,
                    true,
                    cx,
                    |_, _| {},
                ));
            }
            rows.push(
                div()
                    .id("portal-filters-row")
                    .absolute()
                    .top(px(offset))
                    .left(px(INSET))
                    .right(px(INSET))
                    .h(px(self.us(48.0)))
                    .child(
                        glass_island(&self.look)
                            .size_full()
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .child(strip),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    fn set_portal_filter(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(portal) = &mut self.portal
            && let Some(filter) = portal.options.filters.get(index).cloned()
        {
            portal.filter_index = Some(index);
            portal.filter = Some(filter);
        }
        self.refresh_visible();
        cx.notify();
    }

    fn set_portal_choice(&mut self, index: usize, value: String, cx: &mut Context<Self>) {
        if let Some(portal) = &mut self.portal
            && let Some(choice) = portal.choices.get_mut(index)
        {
            choice.selected = value;
        }
        cx.notify();
    }

    fn portal_options_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(portal) = self.portal.as_ref() else {
            return div().into_any_element();
        };
        let mut column = div()
            .id("portal-options")
            .flex()
            .flex_col()
            .gap(px(12.0));
        if self.portal_has_filters() && !portal.options.filters.is_empty() {
            let mut row = div().flex().flex_wrap().gap(px(8.0));
            let filters: Vec<(usize, String, bool)> = portal
                .options
                .filters
                .iter()
                .enumerate()
                .map(|(index, filter)| {
                    let label = if filter.name.trim().is_empty() {
                        "Files".to_owned()
                    } else {
                        filter.name.clone()
                    };
                    (index, label, portal.filter_index == Some(index))
                })
                .collect();
            for (index, label, selected) in filters {
                row = row.child(self.chip_button(
                    format!("portal-opt-filter:{index}"),
                    label,
                    selected,
                    cx,
                    move |this, cx| this.set_portal_filter(index, cx),
                ));
            }
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(self.caption("File type"))
                    .child(row),
            );
        }
        let choice_rows: Vec<(usize, String, String, bool, Vec<(String, String)>)> = portal
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let label = if choice.spec.label.trim().is_empty() {
                    choice.spec.id.clone()
                } else {
                    choice.spec.label.clone()
                };
                (
                    index,
                    label,
                    choice.selected.clone(),
                    choice.spec.options.is_empty(),
                    choice.spec.options.clone(),
                )
            })
            .collect();
        for (index, label, current, is_bool, options) in choice_rows {
            if is_bool {
                let on = current == "true";
                let next = if on { "false" } else { "true" };
                column = column.child(
                    div()
                        .id(format!("portal-choice-toggle:{index}"))
                        .min_h(self.u(TOUCH))
                        .px(self.u(4.0))
                        .flex()
                        .items_center()
                        .gap(self.u(12.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_portal_choice(index, next.to_owned(), cx);
                        }))
                        .child(div().flex_1().text_size(self.u(15.0)).child(label))
                        .child(self.toggle(on)),
                );
            } else {
                let mut choices_row = div().flex().flex_wrap().gap(px(8.0));
                for (value, text) in options {
                    let selected = current == value;
                    let chosen = value.clone();
                    choices_row = choices_row.child(self.chip_button(
                        format!("portal-choice:{index}:{value}"),
                        text,
                        selected,
                        cx,
                        move |this, cx| this.set_portal_choice(index, chosen.clone(), cx),
                    ));
                }
                column = column.child(
                    div()
                        .id(format!("portal-choice:{index}"))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(self.caption(label))
                        .child(choices_row),
                );
            }
        }
        let grid = self.settings.view == ViewMode::Grid;
        column = column.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(self.caption("Layout"))
                .child(
                    div()
                        .id("portal-opt-grid")
                        .min_h(self.u(TOUCH))
                        .px(self.u(4.0))
                        .flex()
                        .items_center()
                        .gap(self.u(12.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_view(cx)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(self.u(15.0))
                                .child(say("Grid view")),
                        )
                        .child(self.toggle(grid)),
                ),
        );
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.sheet_header("Options", cx))
            .child(column)
            .child(
                div().flex().justify_end().child(self.pill(
                    "portal-options-done",
                    "Done",
                    true,
                    cx,
                    |this, window, cx| this.close_sheet(window, cx),
                )),
            )
            .into_any_element()
    }

    fn portal_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let directory_select = self.portal.as_ref().is_some_and(|portal| {
            portal.kind == portal::Kind::OpenFile
                && portal.options.directory
                && portal.options.multiple
        });
        let selecting = self.selection_mode();
        let mut bar = glass_group(&self.look)
            .id("portal-bar")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(self.bar_bottom(0.0))
            .h(px(self.us(40.0) + 16.0))
            .p(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .overflow_x_scroll()
            .overflow_hidden()
            .child(self.pill(
                "portal-cancel",
                "Cancel",
                false,
                cx,
                |this, window, _| this.cancel_portal(window),
            ))
            .child(self.pill("portal-up", "Up", false, cx, |this, _, cx| {
                this.go_up(cx)
            }))
            .child(self.pill(
                "portal-new",
                "New",
                false,
                cx,
                |this, window, cx| this.open_sheet(Sheet::NewFolder, window, cx),
            ));
        if directory_select {
            bar = bar.child(self.pill(
                "portal-select",
                if selecting { "Browse" } else { "Select" },
                false,
                cx,
                |this, _, cx| {
                    if this.selection_mode() {
                        this.clear_selection();
                    } else {
                        this.selecting = true;
                    }
                    cx.notify();
                },
            ));
        }
        bar.child(div().flex_1()).child(self.pill(
            "portal-accept",
            self.portal_accept_label(),
            true,
            cx,
            |this, window, cx| this.confirm_portal(window, cx),
        ))
    }

    fn confirm_portal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(portal) = self.portal.as_ref() else {
            return;
        };
        let kind = portal.kind;
        let directory = portal.options.directory;
        let choices: Vec<(String, String)> = portal
            .choices
            .iter()
            .map(|choice| (choice.spec.id.clone(), choice.selected.clone()))
            .collect();
        let files = portal.options.files.clone();
        let current_filter = if kind == portal::Kind::SaveFiles {
            None
        } else {
            portal.filter.clone()
        };
        let save_name = portal
            .name_input
            .as_ref()
            .map(|input| input.read(cx).text().trim().to_owned());
        let location = self.location.clone();
        let uris: Vec<String> = match kind {
            portal::Kind::OpenFile => {
                let mut dropped = false;
                let uris: Vec<String> = if directory && !self.selection_mode() {
                    match &location {
                        Location::Path(path) => portal::local_uri(path).into_iter().collect(),
                        _ => Vec::new(),
                    }
                } else {
                    let selected = self.selected_entries();
                    let mut uris = Vec::new();
                    for entry in &selected {
                        match entry_portal_uri(entry) {
                            Some(uri) => uris.push(uri),
                            None => dropped = true,
                        }
                    }
                    uris
                };
                if uris.is_empty() {
                    let message = if !directory && dropped {
                        "Only files on this device can be picked"
                    } else if directory {
                        if self.selection_mode() {
                            "Select a folder first"
                        } else {
                            "Choose a folder on this device"
                        }
                    } else {
                        "Choose a file first"
                    };
                    self.flash(message, cx);
                    return;
                }
                uris
            }
            portal::Kind::SaveFile => {
                let folder = match &location {
                    Location::Path(folder) => folder,
                    _ => {
                        self.flash("Choose a folder on this device", cx);
                        return;
                    }
                };
                let name = save_name.unwrap_or_default();
                if portal::safe_name(&name).is_none() {
                    self.flash("Enter a file name", cx);
                    return;
                }
                let Some(uri) = portal::local_uri(&folder.join(name)) else {
                    self.flash("Can't save in this folder", cx);
                    return;
                };
                vec![uri]
            }
            portal::Kind::SaveFiles => {
                let folder = match &location {
                    Location::Path(folder) => folder,
                    _ => {
                        self.flash("Choose a folder on this device", cx);
                        return;
                    }
                };
                let mut uris = Vec::new();
                for name in &files {
                    let Some(safe) = portal::safe_name(name) else {
                        self.flash("Can't save these files here", cx);
                        return;
                    };
                    let Some(uri) = portal::local_uri(&folder.join(safe)) else {
                        self.flash("Can't save in this folder", cx);
                        return;
                    };
                    uris.push(uri);
                }
                uris
            }
        };
        self.finish_portal(uris, choices, current_filter, window);
    }

    fn finish_portal(
        &mut self,
        uris: Vec<String>,
        choices: Vec<(String, String)>,
        current_filter: Option<portal::Filter>,
        window: &mut Window,
    ) {
        let Some(portal) = self.portal.take() else {
            return;
        };
        portal.reply.send(portal::PortalResponse::Selected(portal::Selection {
            uris,
            choices,
            current_filter,
        }));
        window.remove_window();
    }

    fn cancel_portal(&mut self, window: &mut Window) {
        if let Some(portal) = self.portal.take() {
            portal.reply.cancel();
        }
        window.remove_window();
    }

    // ------------------------------------------------------------ bars

    fn top_bar(&self, cx: &mut Context<Self>) -> Div {
        let title: SharedString = if self.pick.is_some() {
            "Choose destination".into()
        } else if let Some(portal) = &self.portal {
            if portal.title.trim().is_empty() {
                portal.kind.default_title().into()
            } else {
                portal.title.clone().into()
            }
        } else {
            self.location.label().into()
        };
        let subtitle: SharedString = if let Some((notice, _)) = &self.notice {
            notice.clone()
        } else if let Some(busy) = &self.busy {
            busy.clone()
        } else if self.portal.is_some() {
            self.portal_subtitle().into()
        } else if let Some(pick) = &self.pick {
            format!(
                "{} {} item{} here",
                pick.mode.verb(),
                pick.sources.len(),
                plural(pick.sources.len())
            )
            .into()
        } else {
            self.location.subtitle().into()
        };
        let mut title_block = div()
            .id("top-title")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .text_size(self.u(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .text_size(self.u(11.0))
                    .text_color(if self.notice.is_some() {
                        self.accent()
                    } else {
                        self.secondary()
                    })
                    .truncate()
                    .child(subtitle),
            );
        if self.portal.is_none() {
            title_block = title_block
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_sheet(Sheet::Location, window, cx)
                }));
        }
        let mut bar = glass_group(&self.look)
            .size_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .child(
                self.icon_button("top-back", Icon::Back, cx, |this, window, cx| {
                    this.back(&Back, window, cx)
                }),
            )
            .child(title_block);
        if self.pick.is_none() {
            bar = bar.child(self.icon_button(
                "top-search",
                Icon::Search,
                cx,
                |this, window, cx| {
                    if this.search_open {
                        this.close_search(cx);
                    } else {
                        this.open_search(window, cx);
                    }
                },
            ));
            if self.portal.is_some() {
                bar = bar.child(self.icon_button(
                    "top-options",
                    Icon::More,
                    cx,
                    |this, window, cx| this.open_sheet(Sheet::PortalOptions, window, cx),
                ));
            } else {
                bar = bar.child(self.icon_button(
                    "top-more",
                    Icon::More,
                    cx,
                    |this, window, cx| this.open_sheet(Sheet::Menu, window, cx),
                ));
            }
        }
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(bar)
    }

    fn search_bar(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .top(px(self.triple() + self.portal_extra_height()))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(self.us(48.0)))
            .child(
                glass_island(&self.look)
                    .size_full()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::Search, px(18.), self.secondary()))
                    .when_some(self.search.clone(), |bar, input| {
                        bar.child(div().flex_1().min_w_0().child(input))
                    })
                    .child(
                        self.icon_button("search-close", Icon::Close, cx, |this, _, cx| {
                            this.close_search(cx)
                        }),
                    ),
            )
    }

    /// The bars in their place above the gesture zone: the select one is
    /// taller, so it rises from under the screen and the everyday one sinks
    /// away on the same spring, the way Denial's own layers trade places.
    fn bottom_bars(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.portal.is_some() {
            return vec![self.portal_bar(cx).into_any_element()];
        }
        let appear = self.select_scale().clamp(0.0, 1.0);
        let mut bars = Vec::new();
        if appear > 0.005 {
            bars.push(self.selection_bar(cx, appear).into_any_element());
        }
        if appear < 0.995 {
            bars.push(self.normal_bar(cx, appear).into_any_element());
        }
        bars
    }

    /// Where a bar's bottom sits, above the shell's gesture zone, lifted by
    /// `rise`.
    fn bar_bottom(&self, rise: f32) -> gpui::Pixels {
        px(GESTURE_INSET + INSET + BAR_LIFT - rise)
    }

    fn selection_bar(&self, cx: &mut Context<Self>, appear: f32) -> Stateful<Div> {
        let one = self.selection.len() == 1;
        let single_file = if one {
            self.entries
                .iter()
                .find(|entry| self.selection.contains(&entry.uri) && !entry.is_dir)
                .cloned()
        } else {
            None
        };
        let rise = (1.0 - appear) * motion::BOTTOM_TRAVEL;
        let actions = div()
            .id("selection-actions")
            .flex()
            .items_center()
            .gap(px(8.))
            .overflow_x_scroll()
            .overflow_hidden()
            .when_some(single_file, |bar, file| {
                bar.child(self.pill(
                    "sel-openwith",
                    "Open with",
                    false,
                    cx,
                    move |this, _, cx| this.choose_app(&file, cx),
                ))
            })
            .child(self.pill("sel-all", "All", false, cx, |this, _, cx| {
                this.selection = this.visible.iter().map(|entry| entry.uri.clone()).collect();
                this.selecting = true;
                cx.notify();
            }))
            .child(self.pill("sel-copy", "Copy", false, cx, |this, _, cx| {
                this.copy_selection(cx)
            }))
            .child(self.pill("sel-move", "Move", false, cx, |this, _, cx| {
                this.start_pick(PickMode::Move, cx)
            }))
            .when(one, |bar| {
                bar.child(
                    self.pill("sel-rename", "Rename", false, cx, |this, window, cx| {
                        this.rename_selected(window, cx)
                    }),
                )
            })
            .when(one, |bar| {
                bar.child(
                    self.pill("sel-props", "Info", false, cx, |this, window, cx| {
                        this.properties_selected(window, cx)
                    }),
                )
            })
            .child(
                self.pill("sel-delete", "Delete", false, cx, |this, window, cx| {
                    this.ask_delete(false, window, cx)
                }),
            )
            .when(self.location == Location::Trash, |bar| {
                bar.child(
                    self.pill("sel-restore", "Restore", false, cx, |this, _, cx| {
                        this.restore_selected(cx)
                    }),
                )
            });
        glass_group(&self.look)
            .id("selection-bar")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(self.bar_bottom(rise))
            .h(px(self.us(40.0) * 2.0 + self.us(8.0) + 16.0))
            .p(px(8.))
            .opacity(appear)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(actions)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(self.u(12.0))
                            .text_color(self.secondary())
                            .child(format!("{} selected", self.selection.len())),
                    )
                    .child(self.pill("sel-done", "Done", true, cx, |this, _, cx| {
                        this.clear_selection();
                        cx.notify();
                    })),
            )
    }

    fn normal_bar(&self, cx: &mut Context<Self>, appear: f32) -> Stateful<Div> {
        let sink = appear * 10.0;
        let bar = glass_group(&self.look)
            .id("bottom-bar")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(self.bar_bottom(-sink))
            .h(px(self.us(40.0) + 16.0))
            .p(px(8.))
            .opacity(1.0 - appear)
            .flex()
            .items_center()
            .gap(px(8.))
            .overflow_x_scroll()
            .overflow_hidden();
        if self.pick.is_some() {
            return bar
                .child(
                    self.pill("pick-cancel", "Cancel", false, cx, |this, _, cx| {
                        this.cancel_pick(cx)
                    }),
                )
                .child(self.pill("pick-up", "Up", false, cx, |this, _, cx| this.go_up(cx)))
                .child(div().flex_1())
                .child(
                    self.pill(
                        "pick-go",
                        if self
                            .pick
                            .as_ref()
                            .is_some_and(|pick| pick.mode == PickMode::Move)
                        {
                            "Move here"
                        } else {
                            "Copy here"
                        },
                        true,
                        cx,
                        |this, _, cx| this.confirm_pick(cx),
                    ),
                );
        }
        bar.child(self.pill("bar-up", "Up", false, cx, |this, _, cx| this.go_up(cx)))
            .child(self.pill(
                "bar-view",
                match self.settings.view {
                    ViewMode::List => "Grid",
                    ViewMode::Grid => "List",
                },
                false,
                cx,
                |this, _, cx| this.toggle_view(cx),
            ))
            .child(
                self.pill("bar-sort", "Sort", false, cx, |this, window, cx| {
                    this.open_sheet(Sheet::Sort, window, cx)
                }),
            )
            .child(self.pill("bar-new", "New", false, cx, |this, window, cx| {
                this.open_sheet(Sheet::NewFolder, window, cx)
            }))
            .child(self.pill("bar-select", "Select", false, cx, |this, _, cx| {
                this.selecting = true;
                cx.notify();
            }))
            .when(self.clipboard.is_some(), |bar| {
                bar.child(self.pill("bar-paste", "Paste", true, cx, |this, _, cx| this.paste(cx)))
            })
    }

    // ------------------------------------------------------------ sheet bodies

    fn menu_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let selection = self.selection_mode();
        let one = self.selection.len() == 1;
        let single_file = if one && selection {
            self.entries
                .iter()
                .find(|entry| self.selection.contains(&entry.uri) && !entry.is_dir)
                .cloned()
        } else {
            None
        };
        let clipboard = self.clipboard.is_some();
        let trash = self.location == Location::Trash;
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(self.sheet_header(if selection { "Selected" } else { "Actions" }, cx))
            .child(
                self.sheet_column()
                    .when(selection, |list| {
                        list.when_some(single_file, |list, file| {
                            list.child(self.action_row(
                                "menu-open-with",
                                "Open with",
                                false,
                                cx,
                                move |this, _, cx| this.choose_app(&file, cx),
                            ))
                        })
                        .child(
                            self.action_row("menu-copy", "Copy", false, cx, |this, _, cx| {
                                this.copy_selection(cx)
                            }),
                        )
                        .child(self.action_row(
                            "menu-copy-to",
                            "Copy to…",
                            false,
                            cx,
                            |this, _, cx| this.start_pick(PickMode::Copy, cx),
                        ))
                        .child(self.action_row(
                            "menu-move",
                            "Move to…",
                            false,
                            cx,
                            |this, _, cx| this.start_pick(PickMode::Move, cx),
                        ))
                        .child(self.action_row(
                            "menu-rename",
                            "Rename",
                            false,
                            cx,
                            |this, window, cx| this.rename_selected(window, cx),
                        ))
                        .when(one, |list| {
                            list.child(self.action_row(
                                "menu-info",
                                "Properties",
                                false,
                                cx,
                                |this, window, cx| this.properties_selected(window, cx),
                            ))
                        })
                        .child(self.action_row(
                            "menu-delete",
                            "Delete",
                            true,
                            cx,
                            |this, window, cx| this.ask_delete(false, window, cx),
                        ))
                        .when(trash, |list| {
                            list.child(self.action_row(
                                "menu-restore",
                                "Restore",
                                false,
                                cx,
                                |this, _, cx| this.restore_selected(cx),
                            ))
                        })
                        .child(div().h(px(8.)))
                    })
                    .child(self.action_row(
                        "menu-new",
                        "New folder",
                        false,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::NewFolder, window, cx),
                    ))
                    .when(clipboard, |list| {
                        list.child(self.action_row(
                            "menu-paste",
                            "Paste",
                            false,
                            cx,
                            |this, _, cx| this.paste(cx),
                        ))
                    })
                    .child(self.action_row(
                        "menu-select-mode",
                        "Select",
                        false,
                        cx,
                        |this, _, cx| {
                            this.selecting = true;
                            cx.notify();
                        },
                    ))
                    .child(self.action_row(
                        "menu-select",
                        "Select all",
                        false,
                        cx,
                        |this, _, cx| {
                            this.selection =
                                this.visible.iter().map(|entry| entry.uri.clone()).collect();
                            this.selecting = true;
                            cx.notify();
                        },
                    ))
                    .child(self.action_row(
                        "menu-view",
                        match self.settings.view {
                            ViewMode::List => "Show as grid",
                            ViewMode::Grid => "Show as list",
                        },
                        false,
                        cx,
                        |this, _, cx| this.toggle_view(cx),
                    ))
                    .child(self.action_row(
                        "menu-sort",
                        "Sort by…",
                        false,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::Sort, window, cx),
                    ))
                    .child(self.toggle_row(
                        "menu-hidden",
                        "Show hidden files",
                        self.settings.show_hidden,
                        cx,
                        |this, _cx| {
                            this.settings.show_hidden = !this.settings.show_hidden;
                            this.settings.save();
                            this.refresh_visible();
                        },
                    ))
                    .child(self.toggle_row(
                        "menu-thumbs",
                        "Thumbnails",
                        self.settings.thumbnails,
                        cx,
                        |this, cx| {
                            this.settings.thumbnails = !this.settings.thumbnails;
                            this.settings.save();
                            this.start_thumbs(cx);
                        },
                    ))
                    .child(self.action_row(
                        "menu-prefs",
                        "Preferences",
                        false,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::Preferences, window, cx),
                    ))
                    .child(self.action_row(
                        "menu-location",
                        "Go to…",
                        false,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::Location, window, cx),
                    ))
                    .child(self.action_row(
                        "menu-network",
                        "Connect to server",
                        false,
                        cx,
                        |this, window, cx| this.open_sheet(Sheet::Share, window, cx),
                    ))
                    .child(
                        self.action_row("menu-refresh", "Refresh", false, cx, |this, _, cx| {
                            this.reload(cx)
                        }),
                    )
                    .when(trash, |list| {
                        list.child(self.action_row(
                            "menu-empty",
                            "Empty trash",
                            true,
                            cx,
                            |this, _, cx| this.empty_trash(cx),
                        ))
                    }),
            )
            .child(div().pt(px(8.)).flex().justify_end().child(self.pill(
                "menu-done",
                "Done",
                true,
                cx,
                |this, window, cx| this.close_sheet(window, cx),
            )))
            .into_any_element()
    }

    fn sort_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let keys = [
            (SortKey::Name, "sort-name"),
            (SortKey::Size, "sort-size"),
            (SortKey::Modified, "sort-modified"),
            (SortKey::Kind, "sort-kind"),
        ];
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.sheet_header("Sort", cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(keys.into_iter().map(|(key, id)| {
                        self.chip_button(
                            id,
                            key.label(),
                            self.settings.sort == key,
                            cx,
                            move |this, cx| {
                                this.settings.sort = key;
                                this.settings.save();
                                this.refresh_visible();
                                cx.notify();
                            },
                        )
                    })),
            )
            .child(self.toggle_row(
                "sort-ascending",
                "Ascending",
                self.settings.ascending,
                cx,
                |this, _cx| {
                    this.settings.ascending = !this.settings.ascending;
                    this.settings.save();
                    this.refresh_visible();
                },
            ))
            .child(div().flex().justify_end().child(self.pill(
                "sort-done",
                "Done",
                true,
                cx,
                |this, window, cx| this.close_sheet(window, cx),
            )))
            .into_any_element()
    }

    fn preferences_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.sheet_header("Preferences", cx))
            .child(
                self.sheet_column()
                    .child(self.toggle_row(
                        "prefs-hidden",
                        "Show hidden files",
                        self.settings.show_hidden,
                        cx,
                        |this, _cx| {
                            this.settings.show_hidden = !this.settings.show_hidden;
                            this.settings.save();
                            this.refresh_visible();
                        },
                    ))
                    .child(self.toggle_row(
                        "prefs-thumbs",
                        "Show thumbnails",
                        self.settings.thumbnails,
                        cx,
                        |this, cx| {
                            this.settings.thumbnails = !this.settings.thumbnails;
                            this.settings.save();
                            this.start_thumbs(cx);
                        },
                    ))
                    .child(
                        div()
                            .pt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(self.caption("Default view"))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(self.chip_button(
                                        "prefs-list",
                                        "List",
                                        self.settings.view == ViewMode::List,
                                        cx,
                                        |this, cx| {
                                            this.settings.view = ViewMode::List;
                                            this.settings.save();
                                            this.refresh_visible();
                                            cx.notify();
                                        },
                                    ))
                                    .child(self.chip_button(
                                        "prefs-grid",
                                        "Grid",
                                        self.settings.view == ViewMode::Grid,
                                        cx,
                                        |this, cx| {
                                            this.settings.view = ViewMode::Grid;
                                            this.settings.save();
                                            this.refresh_visible();
                                            cx.notify();
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(self.caption("Interface size"))
                            .child(
                                div().flex().flex_wrap().gap(px(8.)).children(
                                    [
                                        ("Compact", 0.85),
                                        ("Normal", 1.0),
                                        ("Large", 1.15),
                                        ("Larger", 1.3),
                                    ]
                                    .into_iter()
                                    .map(|(label, scale)| {
                                        self.chip_button(
                                            format!("scale-{label}"),
                                            label,
                                            (self.settings.scale - scale).abs() < 0.01,
                                            cx,
                                            move |this, cx| this.set_scale(scale, cx),
                                        )
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(self.caption("Saved servers"))
                            .when(self.settings.saved_mounts.is_empty(), |list| {
                                list.child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(self.secondary())
                                        .child(say("None yet. Connect to one from Network.")),
                                )
                            })
                            .children(self.settings.saved_mounts.clone().into_iter().map(
                                |mount| {
                                    div()
                                        .min_h(px(44.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(13.))
                                                .truncate()
                                                .child(mount.uri.clone()),
                                        )
                                        .child(self.icon_button(
                                            "remove-saved",
                                            Icon::Close,
                                            cx,
                                            move |this, _, cx| {
                                                this.settings
                                                    .saved_mounts
                                                    .retain(|saved| saved.uri != mount.uri);
                                                this.settings.save();
                                                cx.notify();
                                            },
                                        ))
                                },
                            )),
                    )
                    .child(
                        div()
                            .pt(px(14.))
                            .text_size(px(12.))
                            .text_color(self.secondary())
                            .child(format!(
                                "Files 0.1.0 · Denial {} · GPUI",
                                settings_version()
                            )),
                    ),
            )
            .child(div().flex().justify_end().child(self.pill(
                "prefs-done",
                "Done",
                true,
                cx,
                |this, window, cx| this.close_sheet(window, cx),
            )))
            .into_any_element()
    }

    fn input_sheet(
        &self,
        title: &'static str,
        action: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.sheet_header(title, cx))
            .when_some(self.input.clone(), |sheet, input| {
                sheet.child(self.field(&input))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.pill("input-cancel", "Cancel", false, cx, |this, window, cx| {
                            this.close_sheet(window, cx)
                        }),
                    )
                    .child(self.pill(action, action, true, cx, |this, window, cx| {
                        this.submit_input(window, cx)
                    })),
            )
            .into_any_element()
    }

    fn location_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let crumbs = self.location.crumbs();
        let places = self.places();
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.sheet_header("Go to", cx))
            .when_some(self.input.clone(), |sheet, input| {
                sheet.child(self.field(&input))
            })
            .child(div().flex().justify_end().child(self.pill(
                "location-go",
                "Go",
                true,
                cx,
                |this, window, cx| this.submit_input(window, cx),
            )))
            .child(
                self.sheet_column()
                    .child(self.caption("Path"))
                    .child(
                        div().flex().flex_wrap().gap(px(6.)).children(
                            crumbs
                                .into_iter()
                                .enumerate()
                                .map(|(ix, (label, location))| {
                                    self.chip_button(
                                        format!("crumb-{ix}"),
                                        label,
                                        location == self.location,
                                        cx,
                                        move |this, cx| this.navigate(location.clone(), true, cx),
                                    )
                                }),
                        ),
                    )
                    .child(div().pt(px(8.)).child(self.caption("Places")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .children(places.into_iter().map(|(label, location, glyph)| {
                                div()
                                    .id(format!("place:{label}"))
                                    .h(self.u(40.0))
                                    .px(self.u(12.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .gap(self.u(8.0))
                                    .bg(control_fill(&self.look))
                                    .text_size(self.u(13.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.navigate(location.clone(), true, cx)
                                    }))
                                    .child(self.glyph(glyph, 16.0 * self.scale()))
                                    .child(say(label))
                            })),
                    ),
            )
            .into_any_element()
    }

    fn share_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = self.share.clone() else {
            return div().into_any_element();
        };
        let schemes = ["SMB", "SFTP", "FTP", "WebDAV", "HTTP"];
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.sheet_header("Connect to server", cx))
            .child(div().flex().flex_wrap().gap(px(6.)).children(
                schemes.into_iter().enumerate().map(|(ix, scheme)| {
                    self.chip_button(
                        match ix {
                            0 => "share-smb",
                            1 => "share-sftp",
                            2 => "share-ftp",
                            3 => "share-dav",
                            _ => "share-http",
                        },
                        scheme,
                        form.kind == ix,
                        cx,
                        move |this, cx| {
                            if let Some(share) = &mut this.share {
                                share.kind = ix;
                            }
                            cx.notify();
                        },
                    )
                }),
            ))
            .child(
                self.sheet_column()
                    .child(self.labeled_field("Address", &form.address))
                    .child(self.labeled_field("User", &form.user))
                    .child(self.labeled_field("Password", &form.password))
                    .when(form.kind == 0, |sheet| {
                        sheet.child(self.toggle_row(
                            "share-anonymous",
                            "Guest / anonymous",
                            form.anonymous,
                            cx,
                            |this, cx| {
                                if let Some(share) = &mut this.share {
                                    share.anonymous = !share.anonymous;
                                }
                                cx.notify();
                            },
                        ))
                    })
                    .child(self.toggle_row(
                        "share-remember",
                        "Remember password",
                        form.remember,
                        cx,
                        |this, _cx| {
                            if let Some(share) = &mut this.share {
                                share.remember = !share.remember;
                            }
                        },
                    ))
                    .child(
                        div()
                            .text_size(self.u(12.0))
                            .text_color(self.secondary())
                            .child(say(
                                "Saved servers stay in Preferences. A remembered password is kept in this app's config file, readable only by you.",
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.caption("Saved servers"))
                    .when(self.settings.saved_mounts.is_empty(), |sheet| {
                        sheet.child(
                            div()
                                .text_size(px(13.))
                                .text_color(self.secondary())
                                .child(say("None yet.")),
                        )
                    })
                    .children(self.settings.saved_mounts.clone().into_iter().map(|mount| {
                        let open = mount.clone();
                        let eject = mount.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(self.pill(
                                format!("share-open:{}", mount.uri),
                                mount.label.clone(),
                                false,
                                cx,
                                move |this, _, cx| this.connect_saved(open.clone(), cx),
                            ))
                            .child(self.pill(
                                format!("share-eject:{}", mount.uri),
                                "×",
                                false,
                                cx,
                                move |this, _, cx| this.unmount_saved(eject.clone(), cx),
                            ))
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.pill("share-cancel", "Cancel", false, cx, |this, window, cx| {
                            this.close_sheet(window, cx)
                        }),
                    )
                    .child(
                        self.pill("share-connect", "Connect", true, cx, |this, _, cx| {
                            this.connect_share(cx)
                        }),
                    ),
            )
            .into_any_element()
    }

    fn open_with_sheet(
        &self,
        entry: &Entry,
        handlers: &launcher::Handlers,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let default_id = handlers.default.as_ref().map(|app| app.id.clone());
        let mut list = div()
            .id("openwith-apps")
            .max_h(px(420.))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .flex()
            .flex_col()
            .gap(px(2.));
        if handlers.apps.is_empty() {
            list = list.child(
                div()
                    .pb(px(6.0))
                    .text_size(self.u(12.0))
                    .text_color(self.secondary())
                    .child(say("No app is registered for this kind of file. Pick one:")),
            );
            for app in handlers.others.clone() {
                list = list.child(self.app_row(entry, app, false, cx));
            }
        } else {
            for app in handlers.apps.clone() {
                let is_default = default_id.as_deref() == Some(app.id.as_str());
                list = list.child(self.app_row(entry, app, is_default, cx));
            }
        }
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.sheet_header("Open with", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.entry_art(entry, 40.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(self.u(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(self.u(11.0))
                                    .text_color(self.secondary())
                                    .truncate()
                                    .child(handlers.mime.clone()),
                            ),
                    ),
            )
            .child(list)
            .child(div().flex().justify_end().child(self.pill(
                "openwith-cancel",
                "Cancel",
                false,
                cx,
                |this, window, cx| this.close_sheet(window, cx),
            )))
            .into_any_element()
    }

    fn app_row(
        &self,
        entry: &Entry,
        app: launcher::AppEntry,
        default: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pick_entry = entry.clone();
        let pick_app = app.clone();
        div()
            .id(format!("openwith:{}", app.id))
            .min_h(self.u(TOUCH))
            .px(self.u(10.0))
            .flex()
            .items_center()
            .gap(self.u(10.0))
            .rounded(self.u(10.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_sheet(window, cx);
                this.open_with(&pick_entry, &pick_app, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(self.u(32.0))
                    .rounded(self.u(9.0))
                    .bg(control_fill(&self.look))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Apps, self.u(18.0), self.ink())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(self.u(15.0))
                    .truncate()
                    .child(app.name),
            )
            .when(default, |row| {
                row.child(
                    div()
                        .flex_none()
                        .h(self.u(24.0))
                        .px(self.u(8.0))
                        .rounded_full()
                        .bg(denial_look_gpui::color(self.look.accent, 0.16))
                        .flex()
                        .items_center()
                        .text_size(self.u(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(self.accent())
                        .child(say("Default")),
                )
            })
    }

    fn properties_sheet(&self, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<(&'static str, String)> = vec![
            (
                "Type",
                if entry.is_dir {
                    "Folder".to_owned()
                } else if entry.content_type.is_empty() {
                    "File".to_owned()
                } else {
                    entry.content_type.clone()
                },
            ),
            (
                "Size",
                if entry.is_dir {
                    "Folder".to_owned()
                } else {
                    format_size(entry.size)
                },
            ),
            (
                "Modified",
                entry
                    .modified
                    .map(format_time)
                    .unwrap_or_else(|| "Unknown".to_owned()),
            ),
            (
                "Location",
                entry
                    .path
                    .as_ref()
                    .and_then(|path| path.parent().map(|parent| parent.display().to_string()))
                    .unwrap_or_else(|| entry.uri.clone()),
            ),
        ];
        if entry.hidden {
            rows.push(("Hidden", "Yes".to_owned()));
        }
        if entry.is_symlink {
            rows.push(("Link", "Yes".to_owned()));
        }
        if let Some(original) = &entry.original {
            rows.push(("From", original.display().to_string()));
        }
        if let Some(path) = &entry.path
            && let Ok(meta) = std::fs::metadata(path)
        {
            rows.push((
                "Permissions",
                format!("{:o}", meta.permissions().mode() & 0o777),
            ));
        }
        let rename = entry.clone();
        let delete = entry.clone();
        let open = entry.clone();
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.sheet_header("Properties", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(self.entry_art(entry, 52.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(self.u(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(entry.name.clone()),
                    ),
            )
            .child(
                self.sheet_column()
                    .children(rows.into_iter().map(|(label, value)| {
                        div()
                            .py(self.u(6.0))
                            .flex()
                            .items_start()
                            .gap(self.u(12.0))
                            .child(
                                div()
                                    .w(self.u(88.0))
                                    .flex_none()
                                    .text_size(self.u(12.0))
                                    .text_color(self.secondary())
                                    .child(say(label)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(self.u(13.0))
                                    .child(value),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        self.pill("props-open", "Open", false, cx, move |this, window, cx| {
                            this.close_sheet(window, cx);
                            if open.is_dir {
                                this.navigate(Location::from_entry(&open), true, cx);
                            } else {
                                this.open_file(&open, cx);
                            }
                        }),
                    )
                    .child(self.pill(
                        "props-rename",
                        "Rename",
                        false,
                        cx,
                        move |this, window, cx| {
                            this.open_sheet(Sheet::Rename(rename.clone()), window, cx)
                        },
                    ))
                    .child(self.pill(
                        "props-delete",
                        "Delete",
                        true,
                        cx,
                        move |this, window, cx| {
                            this.open_sheet(
                                Sheet::ConfirmDelete {
                                    entries: vec![delete.clone()],
                                    permanent: false,
                                },
                                window,
                                cx,
                            )
                        },
                    ))
                    .child(div().flex_1())
                    .child(
                        self.pill("props-done", "Done", true, cx, |this, window, cx| {
                            this.close_sheet(window, cx)
                        }),
                    ),
            )
            .into_any_element()
    }

    fn delete_sheet(
        &self,
        entries: &[Entry],
        permanent: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = entries.to_vec();
        let count = entries.len();
        let names: Vec<String> = entries
            .iter()
            .take(5)
            .map(|entry| entry.name.clone())
            .collect();
        let confirm = entries.clone();
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.sheet_header(
                if permanent {
                    "Delete for good?"
                } else {
                    "Move to Trash?"
                },
                cx,
            ))
            .child(
                div()
                    .text_size(self.u(14.0))
                    .child(format!("{count} item{}", plural(count))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(names.into_iter().map(|name| {
                        div()
                            .text_size(self.u(13.0))
                            .text_color(self.secondary())
                            .truncate()
                            .child(name)
                    }))
                    .when(count > 5, |list| {
                        list.child(
                            div()
                                .text_size(self.u(13.0))
                                .text_color(self.secondary())
                                .child(format!("and {} more", count - 5)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.pill("delete-cancel", "Cancel", false, cx, |this, window, cx| {
                            this.close_sheet(window, cx)
                        }),
                    )
                    .child(self.pill(
                        "delete-confirm",
                        if permanent { "Delete" } else { "Trash" },
                        true,
                        cx,
                        move |this, window, cx| {
                            this.close_sheet(window, cx);
                            this.delete_entries(confirm.clone(), permanent, cx);
                        },
                    )),
            )
            .into_any_element()
    }

    fn sheet_layer(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let sheet = self.sheet.clone()?;
        let id = sheet.id();
        let body: AnyElement = match sheet {
            Sheet::Menu => self.menu_sheet(cx),
            Sheet::Sort => self.sort_sheet(cx),
            Sheet::Preferences => self.preferences_sheet(cx),
            Sheet::NewFolder => self.input_sheet("New folder", "Create", cx),
            Sheet::Rename(_) => self.input_sheet("Rename", "Rename", cx),
            Sheet::Properties(entry) => self.properties_sheet(&entry, cx),
            Sheet::Share => self.share_sheet(cx),
            Sheet::OpenWith { entry, handlers } => self.open_with_sheet(&entry, &handlers, cx),
            Sheet::ConfirmDelete { entries, permanent } => {
                self.delete_sheet(&entries, permanent, cx)
            }
            Sheet::Location => self.location_sheet(cx),
            Sheet::PortalOptions => self.portal_options_sheet(cx),
        };
        Some(self.modal(motion::DIM_ALPHA, body, id, cx))
    }
}

impl Render for FilesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.settle_overlay(now);
        let shown = self.selection_mode();
        if shown != self.selection_shown {
            self.selection_shown = shown;
            self.select_spring
                .set_target(if shown { 1.0 } else { 0.0 }, now);
        }
        self.select_spring.advance(now);
        self.page_spring.advance(now);
        denial_look_gpui::motion::drive(
            window,
            self.overlay.is_some()
                || self.closing.is_some()
                || self.press.is_some()
                || !self.select_spring.at_rest()
                || !self.page_spring.at_rest(),
        );
        let content = self.content(window, cx);
        let top = self.top_bar(cx);
        let portal_rows = self.portal_header_rows(cx);
        let search = self.search_open.then(|| self.search_bar(cx));
        let bars = self.bottom_bars(cx);
        let sheet = self.sheet_layer(cx);
        let mut root = div()
            .id("files-root")
            .size_full()
            .relative()
            .key_context("Files")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .child(content)
            .child(top);
        for row in portal_rows {
            root = root.child(row);
        }
        root = root.when_some(search, |root, search| root.child(search));
        for bar in bars {
            root = root.child(bar);
        }
        root.when_some(sheet, |root, sheet| root.child(sheet))
    }
}

// ---------------------------------------------------------------- helpers

fn portal_home() -> PathBuf {
    vfs::home().unwrap_or_else(|| PathBuf::from("/"))
}

/// The `file://` URI of an entry if it names something on this device, as the
/// portal backend is required to return. Entries on a remote share have no
/// local URI and are discarded.
fn entry_portal_uri(entry: &Entry) -> Option<String> {
    if let Some(path) = &entry.path
        && let Some(uri) = portal::local_uri(path)
    {
        return Some(uri);
    }
    portal::normalize_uri(&entry.uri)
}

/// The folder a picker opens in: the caller's suggestion when it is a real
/// folder, otherwise the home folder.
fn portal_start_dir(kind: &portal::Kind, options: &portal::Options) -> PathBuf {
    let suggested: Option<PathBuf> = match kind {
        portal::Kind::SaveFile => options
            .current_file
            .as_deref()
            .and_then(|file| file.parent())
            .filter(|parent| parent.is_dir())
            .map(PathBuf::from)
            .or_else(|| options.current_folder.clone().filter(|folder| folder.is_dir())),
        _ => options
            .current_folder
            .clone()
            .filter(|folder| folder.is_dir()),
    };
    suggested.unwrap_or_else(portal_home)
}

/// The filename a SaveFile picker starts with.
fn portal_save_name(options: &portal::Options, _filter: Option<&portal::Filter>) -> String {
    if let Some(name) = options.current_name.as_deref()
        && let Some(safe) = portal::safe_name(name.trim())
    {
        return safe.to_owned();
    }
    options
        .current_file
        .as_deref()
        .and_then(|file| file.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .and_then(|name| portal::safe_name(&name).map(|safe| safe.to_owned()))
        .unwrap_or_default()
}

fn window_options(cx: &App, title: SharedString) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            ..Default::default()
        }),
        app_id: Some("io.github.coffeecode3d.Files".into()),
        ..Default::default()
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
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

fn settings_version() -> String {
    std::env::var("DENIAL_VERSION").unwrap_or_else(|_| "0.7".to_owned())
}

fn main() {
    let mut service = false;
    let mut initial: Option<String> = None;
    for arg in std::env::args().skip(1) {
        if arg == "--service" {
            service = true;
        } else if arg.starts_with('-') {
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

            if service {
                // D-Bus activation starts us with no windows. Stay alive while
                // there are none so the next portal request can open a picker.
                cx.set_quit_mode(gpui::QuitMode::Explicit);
                let (requests_tx, requests_rx) =
                    async_channel::unbounded::<portal::PortalRequest>();
                portal::spawn(requests_tx);
                cx.spawn(async move |cx| {
                    while let Ok(request) = requests_rx.recv().await {
                        let title: SharedString = if request.title.trim().is_empty() {
                            request.kind.default_title().to_owned().into()
                        } else {
                            request.title.clone().into()
                        };
                        let options = cx.update(|cx| window_options(cx, title));
                        let opened = cx
                            .open_window(options, move |window, cx| {
                                cx.new(|cx| FilesApp::new_portal(window, cx, request))
                            })
                            .await;
                        if let Ok(handle) = opened {
                            // Bring the picker in front of the app that asked
                            // for it; the service itself has no other windows.
                            let _ = handle.update(cx, |_, window, _| window.activate_window());
                            cx.update(|cx| cx.activate(true));
                        }
                    }
                })
                .detach();
            } else {
                cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
                let initial = initial.clone();
                let opened = cx.open_window(
                    window_options(cx, "Files".into()),
                    move |window, cx| {
                        let initial = initial.clone();
                        cx.new(move |cx| FilesApp::new(window, cx, initial))
                    },
                );
                opened.detach();
                cx.activate(true);
            }
        });
}
