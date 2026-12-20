//! Text Editor for Denial phones: a file browser and a syntax-highlighted
//! code editor with line numbers, IME input, undo and saving, drawn with the
//! shell's own glass, islands, chips and motion.

mod document;
mod editor;
mod syntax;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP};
use denial_look::palette::DESTRUCTIVE;
use denial_look::{INSET, Look, SettingsWatch, Tween, motion};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::motion::{Blink, drive, keep_blinking};
use denial_look_gpui::{
    Icon, backing, chip, color, control_fill, glass_group, icon, island, island_run, modal_layer,
    modal_sheet, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, Div,
    Element, ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    Font, FontWeight, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    Style, Subscription, Task, TextAlign, TextInputConfiguration, UTF16Selection, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, div, fill, point, prelude::*,
    px, relative, size,
};
use gpui_platform::application;
use unicode_segmentation::UnicodeSegmentation;

use crate::document::Document;
use crate::editor::{EditorLayout, Metrics};
use crate::syntax::Language;

actions!(
    text_editor,
    [
        Back,
        NewDocument,
        OpenFile,
        SaveDocument,
        SaveAs,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        SelectAll,
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        Home,
        End,
        SelectHome,
        SelectEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        DeleteWordRight,
        Enter,
        Tab,
    ]
);

const EDITOR_TEXT: f32 = 14.0;
const EDITOR_LINE: f32 = 21.0;
const EDITOR_PAD_Y: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Browser,
    Editor,
}

#[derive(Clone)]
enum Pending {
    New,
    Open(PathBuf),
}

#[derive(Clone)]
enum Sheet {
    SaveAs { directory: PathBuf },
    Discard(Pending),
}

#[derive(Clone)]
struct BrowserEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}

#[derive(Clone, PartialEq)]
struct LayoutKey {
    revision: u64,
    width: u32,
    font_size: u32,
    line_height: u32,
    language: Language,
    marked: Option<Range<usize>>,
}

pub struct TextEditor {
    look: Look,
    font: Font,
    mono: Font,
    focus_handle: FocusHandle,
    status_top: f32,
    viewport: (f32, f32),

    doc: Document,
    has_document: bool,
    screen: Screen,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    blink: Blink,
    scroll: ScrollHandle,
    last_layout: Option<Rc<EditorLayout>>,
    layout_key: Option<LayoutKey>,
    last_bounds: Option<Bounds<Pixels>>,
    reveal: bool,
    is_selecting: bool,

    browser_dir: PathBuf,
    browser_entries: Vec<BrowserEntry>,
    browser_scroll: ScrollHandle,

    sheet: Option<Sheet>,
    sheet_motion: Option<Tween>,
    sheet_closing: Option<Tween>,
    input: Option<Entity<TextInput>>,
    input_sub: Option<Subscription>,

    page_motion: Option<Tween>,
    notice: Option<(String, Tween)>,

    _settings: Task<()>,
    _blink: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for TextEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn mono_font(installed: &[String]) -> Font {
    for family in [
        "Adwaita Mono",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
        "Noto Mono",
        "Ubuntu Mono",
        "JetBrains Mono",
        "Fira Code",
    ] {
        if installed.iter().any(|name| name == family) {
            return gpui::font(family);
        }
    }
    gpui::font("monospace")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/coffee"))
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn read_entries(dir: &Path) -> Result<Vec<BrowserEntry>, String> {
    let mut entries = Vec::new();
    if let Some(parent) = dir.parent()
        && parent != dir
    {
        entries.push(BrowserEntry {
            name: "..".to_owned(),
            path: parent.to_path_buf(),
            is_dir: true,
            size: 0,
        });
    }
    let listing = std::fs::read_dir(dir)
        .map_err(|error| format!("Could not open {}: {error}", dir.display()))?;
    for item in listing.flatten() {
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let meta = item.metadata().ok();
        let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
        let size = meta.as_ref().map_or(0, |meta| meta.len());
        entries.push(BrowserEntry {
            name,
            path,
            is_dir,
            size,
        });
    }
    entries.sort_by(|a, b| {
        if a.name == ".." {
            return std::cmp::Ordering::Less;
        }
        if b.name == ".." {
            return std::cmp::Ordering::Greater;
        }
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

impl TextEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Look::load();
        let installed = cx.text_system().all_font_names();
        let font = gpui::font(look.font_family(&installed));
        let mono = mono_font(&installed);
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);

        let mut doc = Document::untitled();
        let mut has_document = false;
        let mut screen = Screen::Browser;
        let mut browser_dir = home_dir();
        let mut notice: Option<(String, Tween)> = None;

        let arg = std::env::args().skip(1).find(|arg| !arg.starts_with("--"));
        if let Some(arg) = arg {
            let path = PathBuf::from(&arg);
            if path.is_dir() {
                browser_dir = path;
            } else {
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                    && parent.is_dir()
                {
                    browser_dir = parent.to_path_buf();
                }
                match Document::open(&path) {
                    Ok(opened) => {
                        doc = opened;
                        has_document = true;
                        screen = Screen::Editor;
                    }
                    Err(error) => {
                        notice = Some((error, look.tween(motion::NOTICE)));
                    }
                }
            }
        }

        let browser_entries = read_entries(&browser_dir).unwrap_or_else(|error| {
            notice = Some((error, look.tween(motion::NOTICE)));
            Vec::new()
        });

        let view = Self {
            look,
            font,
            mono,
            focus_handle: cx.focus_handle(),
            status_top,
            viewport: (0.0, 0.0),
            doc,
            has_document,
            screen,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            blink: Blink::default(),
            scroll: ScrollHandle::new(),
            last_layout: None,
            layout_key: None,
            last_bounds: None,
            reveal: has_document,
            is_selecting: false,
            browser_dir,
            browser_entries,
            browser_scroll: ScrollHandle::new(),
            sheet: None,
            sheet_motion: None,
            sheet_closing: None,
            input: None,
            input_sub: None,
            page_motion: None,
            notice,
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _blink: keep_blinking(cx, |view: &Self| view.blink_state()),
            _subscriptions: insets.into_iter().collect(),
        };
        window.focus(&view.focus_handle, cx);
        view
    }

    /// Takes Denial's look afresh whenever its settings or wallpaper accent
    /// change.
    async fn follow_settings(this: gpui::WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("text-editor: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("text-editor: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            if this
                .update(cx, |view, cx| view.take_look(look, cx))
                .is_err()
            {
                return;
            }
        }
    }

    fn take_look(&mut self, look: Look, cx: &mut Context<Self>) {
        let installed = cx.text_system().all_font_names();
        self.font = gpui::font(look.font_family(&installed));
        self.mono = mono_font(&installed);
        self.look = look;
        self.last_layout = None;
        self.layout_key = None;
        if let Some(input) = &self.input {
            let look = &self.look;
            input.update(cx, |input, cx| input.restyle(look, cx));
        }
        cx.notify();
    }

    fn ink(&self) -> Hsla {
        solid(self.look.palette.foreground)
    }

    fn secondary(&self) -> Hsla {
        solid(self.look.palette.secondary)
    }

    fn accent(&self) -> Hsla {
        solid(self.look.accent)
    }

    fn landscape(&self) -> bool {
        let (vw, vh) = self.viewport;
        vw >= 640.0 && vw > vh * 1.15
    }

    /// Whether keystrokes and the on-screen keyboard edit the document.
    fn editing_active(&self) -> bool {
        self.has_document && (self.screen == Screen::Editor || self.landscape())
    }

    fn blink_state(&self) -> Option<Blink> {
        self.editing_active().then_some(self.blink)
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn reset_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.blink.restart();
        self.scroll = ScrollHandle::new();
        self.last_layout = None;
        self.layout_key = None;
        self.last_bounds = None;
        self.reveal = true;
        self.is_selecting = false;
        self.page_motion = Some(self.look.tween(motion::IN));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn show_browser(&mut self, cx: &mut Context<Self>) {
        if self.screen == Screen::Editor {
            self.screen = Screen::Browser;
            self.page_motion = Some(self.look.tween(motion::IN));
            self.reload_browser(cx);
            cx.notify();
        }
    }

    fn resume_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_document {
            self.screen = Screen::Editor;
            self.page_motion = Some(self.look.tween(motion::IN));
            self.reveal = true;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn reload_browser(&mut self, cx: &mut Context<Self>) {
        match read_entries(&self.browser_dir) {
            Ok(entries) => self.browser_entries = entries,
            Err(error) => {
                self.browser_entries = Vec::new();
                self.flash(error, cx);
            }
        }
    }

    fn browser_up(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(parent) = self.browser_dir.parent() else {
            return false;
        };
        if parent == self.browser_dir {
            return false;
        }
        self.browser_dir = parent.to_path_buf();
        self.browser_scroll = ScrollHandle::new();
        self.reload_browser(cx);
        true
    }

    fn flash(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some((text.into(), self.look.tween(motion::NOTICE)));
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_some() {
            self.close_sheet(window, cx);
            return;
        }
        if !self.landscape() && self.screen == Screen::Editor && self.has_document {
            self.show_browser(cx);
            return;
        }
        if self.browser_scroll.offset().y != px(0.) {
            self.browser_scroll = ScrollHandle::new();
        }
        if !self.browser_up(cx) {
            window.remove_window();
        } else {
            cx.notify();
        }
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        self.go_back(window, cx);
    }

    fn new_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sheet(window, cx);
        self.doc = Document::untitled();
        self.has_document = true;
        self.screen = Screen::Editor;
        self.reset_editor(window, cx);
    }

    fn request_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_document && self.doc.is_dirty() {
            self.open_sheet(Sheet::Discard(Pending::New), window, cx);
        } else {
            self.new_document(window, cx);
        }
    }

    fn new_doc_action(&mut self, _: &NewDocument, window: &mut Window, cx: &mut Context<Self>) {
        self.request_new(window, cx);
    }

    fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match Document::open(path) {
            Ok(doc) => {
                self.doc = doc;
                self.has_document = true;
                self.screen = Screen::Editor;
                self.reset_editor(window, cx);
            }
            Err(error) => self.flash(error, cx),
        }
    }

    fn request_open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_document && self.doc.is_dirty() {
            self.open_sheet(Sheet::Discard(Pending::Open(path)), window, cx);
        } else {
            self.open_path(&path, window, cx);
        }
    }

    fn apply_pending(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sheet(window, cx);
        match pending {
            Pending::New => self.new_document(window, cx),
            Pending::Open(path) => self.open_path(&path, window, cx),
        }
    }

    fn activate_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.browser_entries.get(index).cloned() else {
            return;
        };
        if entry.is_dir {
            self.browser_dir = entry.path;
            self.browser_scroll = ScrollHandle::new();
            self.reload_browser(cx);
            cx.notify();
        } else {
            self.request_open(entry.path, window, cx);
        }
    }

    // ------------------------------------------------------------ files

    fn save_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.doc.path.clone() else {
            self.request_save_as(window, cx);
            return;
        };
        match self.doc.save(&path) {
            Ok(()) => {
                self.last_layout = None;
                self.layout_key = None;
                self.flash("Saved", cx);
            }
            Err(error) => self.flash(error, cx),
        }
    }

    fn request_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document {
            return;
        }
        let directory = self
            .doc
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.browser_dir.clone());
        self.open_sheet(Sheet::SaveAs { directory }, window, cx);
    }

    fn save_action(&mut self, _: &SaveDocument, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_document {
            self.save_document(window, cx);
        }
    }

    fn save_as_action(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.request_save_as(window, cx);
    }

    fn suggested_name(&self) -> String {
        if let Some(name) = self
            .doc
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
        {
            return name.to_owned();
        }
        match self.doc.language {
            Language::PlainText => "untitled.txt".to_owned(),
            Language::Rust => "untitled.rs".to_owned(),
            Language::Python => "untitled.py".to_owned(),
            Language::JavaScript => "untitled.js".to_owned(),
            _ => "untitled.txt".to_owned(),
        }
    }

    // ------------------------------------------------------------ editing

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.doc.text.len());
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.reveal = true;
        self.blink.restart();
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.doc.text.len());
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reveal = true;
        self.blink.restart();
        cx.notify();
    }

    fn replace_range(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if range.start > range.end || range.end > self.doc.text.len() {
            return;
        }
        if !self.doc.text.is_char_boundary(range.start)
            || !self.doc.text.is_char_boundary(range.end)
        {
            return;
        }
        let before = self.cursor_offset();
        let after = range.start + text.len();
        let Some(cursor) = self.doc.replace(range, text, before, after) else {
            return;
        };
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.reveal = true;
        self.blink.restart();
        self.last_layout = None;
        self.layout_key = None;
        cx.notify();
    }

    fn replace_selection(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.selected_range.clone();
        self.replace_range(range, text, cx);
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.doc
            .text
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.doc
            .text
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.doc.text.len())
    }

    fn previous_word_start(&self, offset: usize) -> usize {
        self.doc
            .text
            .split_word_bound_indices()
            .rev()
            .find_map(|(index, segment)| {
                (index < offset && segment.chars().any(char::is_alphanumeric)).then_some(index)
            })
            .unwrap_or(0)
    }

    fn next_word_end(&self, offset: usize) -> usize {
        self.doc
            .text
            .split_word_bound_indices()
            .find_map(|(index, segment)| {
                let end = index + segment.len();
                (end > offset && segment.chars().any(char::is_alphanumeric)).then_some(end)
            })
            .unwrap_or(self.doc.text.len())
    }

    fn move_line(&mut self, lines: f32, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.clone() else {
            return;
        };
        let at = layout.position_for_offset(self.cursor_offset());
        let target = point(at.x, at.y + layout.line_height * (0.5 + lines));
        let offset = layout.index_for_point(target);
        self.move_to(offset, cx);
    }

    fn select_line(&mut self, lines: f32, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.clone() else {
            return;
        };
        let at = layout.position_for_offset(self.cursor_offset());
        let target = point(at.x, at.y + layout.line_height * (0.5 + lines));
        let offset = layout.index_for_point(target);
        self.select_to(offset, cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let previous = self.previous_boundary(self.cursor_offset());
            if previous == self.cursor_offset() {
                return;
            }
            self.selected_range = previous..self.cursor_offset();
            self.selection_reversed = false;
        }
        self.replace_selection("", cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                return;
            }
            self.selected_range = self.cursor_offset()..next;
            self.selection_reversed = false;
        }
        self.replace_selection("", cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let offset = self.previous_boundary(self.cursor_offset());
            self.move_to(offset, cx);
        } else {
            let offset = self.selected_range.start;
            self.move_to(offset, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let offset = self.next_boundary(self.cursor_offset());
            self.move_to(offset, cx);
        } else {
            let offset = self.selected_range.end;
            self.move_to(offset, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.move_line(-1.0, cx);
        }
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.move_line(1.0, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.previous_boundary(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.next_boundary(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.select_line(-1.0, cx);
        }
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.select_line(1.0, cx);
        }
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        let offset = self.doc.cursor_home(self.cursor_offset());
        self.move_to(offset, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        let offset = self.doc.cursor_end(self.cursor_offset());
        self.move_to(offset, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.doc.cursor_home(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.doc.cursor_end(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.previous_word_start(self.cursor_offset());
            self.move_to(offset, cx);
        }
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.next_word_end(self.cursor_offset());
            self.move_to(offset, cx);
        }
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.previous_word_start(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            let offset = self.next_word_end(self.cursor_offset());
            self.select_to(offset, cx);
        }
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let start = self.previous_word_start(self.cursor_offset());
            if start == self.cursor_offset() {
                return;
            }
            self.selected_range = start..self.cursor_offset();
            self.selection_reversed = false;
        }
        self.replace_selection("", cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if self.selected_range.is_empty() {
            let end = self.next_word_end(self.cursor_offset());
            if end == self.cursor_offset() {
                return;
            }
            self.selected_range = self.cursor_offset()..end;
            self.selection_reversed = false;
        }
        self.replace_selection("", cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        self.selected_range = 0..self.doc.text.len();
        self.selection_reversed = false;
        self.reveal = true;
        self.blink.restart();
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() || self.selected_range.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(
            self.doc.text[self.selected_range.clone()].to_owned(),
        ));
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() || self.selected_range.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(
            self.doc.text[self.selected_range.clone()].to_owned(),
        ));
        self.replace_selection("", cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_selection(&text, cx);
        }
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.replace_selection("\n", cx);
        }
    }

    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_active() {
            self.replace_selection("    ", cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if let Some(cursor) = self.doc.undo() {
            self.selected_range = cursor..cursor;
            self.selection_reversed = false;
            self.marked_range = None;
            self.reveal = true;
            self.blink.restart();
            self.last_layout = None;
            self.layout_key = None;
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_active() {
            return;
        }
        if let Some(cursor) = self.doc.redo() {
            self.selected_range = cursor..cursor;
            self.selection_reversed = false;
            self.marked_range = None;
            self.reveal = true;
            self.blink.restart();
            self.last_layout = None;
            self.layout_key = None;
            cx.notify();
        }
    }

    // ------------------------------------------------------------ mouse

    fn on_editor_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_document {
            return;
        }
        window.focus(&self.focus_handle, cx);
        window.request_virtual_keyboard();
        self.is_selecting = true;
        self.blink.restart();
        if let Some(offset) = self.index_for_mouse(event.position) {
            if event.modifiers.shift {
                self.select_to(offset, cx);
            } else {
                self.move_to(offset, cx);
            }
        } else {
            cx.notify();
        }
    }

    fn on_editor_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        if let Some(offset) = self.index_for_mouse(event.position) {
            self.select_to(offset, cx);
        }
    }

    fn on_editor_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn index_for_mouse(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.last_bounds?;
        let layout = self.last_layout.as_ref()?;
        let scroll = self.scroll.offset();
        let local = point(
            position.x - bounds.origin.x - scroll.x,
            position.y - bounds.origin.y - scroll.y - px(EDITOR_PAD_Y),
        );
        Some(layout.index_for_point(local))
    }

    // ------------------------------------------------------------ layout

    fn ensure_layout(&mut self, width: Pixels, window: &Window) -> Rc<EditorLayout> {
        let metrics = Metrics::of(window);
        let key = LayoutKey {
            revision: self.doc.revision,
            width: f32::from(width).to_bits(),
            font_size: f32::from(metrics.font_size).to_bits(),
            line_height: f32::from(metrics.line_height).to_bits(),
            language: self.doc.language,
            marked: self.marked_range.clone(),
        };
        if self.last_layout.is_none() || self.layout_key.as_ref() != Some(&key) {
            let layout = EditorLayout::build(
                &self.doc,
                &self.look,
                &metrics,
                width,
                self.marked_range.clone(),
                window,
            );
            self.last_layout = Some(Rc::new(layout));
            self.layout_key = Some(key);
        }
        self.last_layout.clone().expect("layout just built")
    }

    fn reveal_cursor(
        &mut self,
        layout: &EditorLayout,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        if !self.reveal || !self.focus_handle.is_focused(window) {
            return;
        }
        let at = layout.position_for_offset(self.cursor_offset());
        let cursor_top = bounds.origin + point(at.x, at.y + px(EDITOR_PAD_Y));
        let view = self.scroll.bounds();
        let bottom = cursor_top.y + layout.line_height + px(EDITOR_PAD_Y);
        let shift = if cursor_top.y < view.top() + px(EDITOR_PAD_Y) {
            view.top() + px(EDITOR_PAD_Y) - cursor_top.y
        } else if bottom > view.bottom() - px(EDITOR_PAD_Y) {
            view.bottom() - px(EDITOR_PAD_Y) - bottom
        } else {
            px(0.)
        };
        if shift != px(0.) {
            let offset = self.scroll.offset();
            self.scroll.set_offset(point(offset.x, offset.y + shift));
            window.request_animation_frame();
        }
    }

    // ------------------------------------------------------------ utf16

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.doc.text.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.doc.text.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
}

impl EntityInputHandler for TextEditor {
    fn text_input_configuration(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> TextInputConfiguration {
        TextInputConfiguration::default()
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.doc.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            self.last_layout = None;
            self.layout_key = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editing_active() {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.replace_range(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editing_active() {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let before = self.cursor_offset();
        let after = range.start + new_text.len();
        let Some(cursor) = self.doc.replace(range.clone(), new_text, before, after) else {
            return;
        };
        let offset_in_text = |offset: usize| -> usize {
            let mut utf8_offset = 0;
            let mut utf16_count = 0;
            for ch in new_text.chars() {
                if utf16_count >= offset {
                    break;
                }
                utf16_count += ch.len_utf16();
                utf8_offset += ch.len_utf8();
            }
            utf8_offset
        };
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|range_utf16| {
                let start = offset_in_text(range_utf16.start);
                let end = offset_in_text(range_utf16.end);
                range.start + start..range.start + end
            })
            .unwrap_or(cursor..cursor);
        self.selection_reversed = false;
        self.reveal = true;
        self.blink.restart();
        self.last_layout = None;
        self.layout_key = None;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let origin = bounds.origin + point(px(0.), px(EDITOR_PAD_Y));
        let start = origin + layout.position_for_offset(range.start);
        let end = origin + layout.position_for_offset(range.end);
        let right = if end.y == start.y { end.x } else { start.x };
        Some(Bounds::from_corners(
            start,
            point(right, start.y + layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds?;
        let layout = self.last_layout.as_ref()?;
        let scroll = self.scroll.offset();
        let local = point - bounds.origin - scroll - gpui::point(px(0.), px(EDITOR_PAD_Y));
        let utf8_index = layout.index_for_point(local);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct EditorElement {
    editor: Entity<TextEditor>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Rc<EditorLayout>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let editor = self.editor.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let width = width.unwrap_or(px(360.)).max(px(120.));
            let height = editor.update(cx, |editor, _| editor.ensure_layout(width, window).height);
            size(width, height + px(EDITOR_PAD_Y * 2.0))
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.editor.update(cx, |editor, _| {
            editor.last_bounds = Some(bounds);
            let layout = editor.ensure_layout(bounds.size.width, window);
            editor.reveal_cursor(&layout, bounds, window);
            layout
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, foreground, accent, selected, cursor, focused, active, blink_visible) = {
            let editor = self.editor.read(cx);
            (
                editor.focus_handle.clone(),
                editor.look.palette.foreground,
                editor.look.accent,
                editor.selected_range.clone(),
                editor.cursor_offset(),
                editor.focus_handle.is_focused(window),
                editor.editing_active(),
                editor.blink.visible(Instant::now()),
            )
        };
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let origin = bounds.origin + point(px(0.), px(EDITOR_PAD_Y));
        if focused && active {
            let line = layout.line_bounds(cursor);
            window.paint_quad(fill(
                Bounds::new(origin + line.origin, line.size),
                color(foreground, 0.045),
            ));
        }
        if !selected.is_empty() {
            for quad in layout.selection_bounds(selected.clone()) {
                window.paint_quad(fill(
                    Bounds::new(origin + quad.origin, quad.size),
                    color(accent, 0.30),
                ));
            }
        }
        for (index, line) in layout.lines.iter().enumerate() {
            if let Some(number) = layout.numbers.get(index) {
                let _ = number.paint(
                    origin + point(px(0.), line.y),
                    layout.line_height,
                    TextAlign::Right,
                    Some(layout.number_width),
                    window,
                    cx,
                );
            }
            if let Some(shaped) = &line.shaped {
                let _ = shaped.paint(
                    origin + point(layout.gutter, line.y),
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
        if focused && active && window.is_window_active() && selected.is_empty() && blink_visible {
            let at = layout.position_for_offset(cursor);
            window.paint_quad(fill(
                Bounds::new(origin + at, size(px(2.0), layout.line_height)),
                solid(accent),
            ));
        }
    }
}

impl TextEditor {
    // ------------------------------------------------------------ sheets

    fn sheet_appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.sheet_closing {
            1.0 - closing.progress(now)
        } else {
            self.sheet_motion.map_or(1.0, |tween| tween.progress(now))
        }
    }

    fn settle_sheet(&mut self, now: Instant) {
        if self.sheet_closing.is_some_and(|tween| !tween.running(now)) {
            self.sheet_closing = None;
            self.sheet = None;
            self.input = None;
            self.input_sub = None;
        }
        if self.sheet_motion.is_some_and(|tween| !tween.running(now)) {
            self.sheet_motion = None;
        }
    }

    fn animating(&self, now: Instant) -> bool {
        self.sheet_motion.is_some_and(|tween| tween.running(now))
            || self.sheet_closing.is_some_and(|tween| tween.running(now))
            || self.page_motion.is_some_and(|tween| tween.running(now))
            || self
                .notice
                .as_ref()
                .is_some_and(|(_, tween)| tween.running(now))
    }

    fn open_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        let mut input = None;
        let mut input_sub = None;
        if matches!(sheet, Sheet::SaveAs { .. }) {
            let field = cx.new(|cx| TextInput::new("File name", &self.look, 1, cx));
            field.update(cx, |input, cx| input.set_text_size(16.0, cx));
            let name = self.suggested_name();
            field.update(cx, |input, cx| input.set_text(name, cx));
            let handle = field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            window.request_virtual_keyboard();
            input_sub = Some(cx.subscribe_in(
                &field,
                window,
                |this, _input, _: &Submitted, window, cx| this.submit_input(window, cx),
            ));
            input = Some(field);
        }
        self.sheet = Some(sheet);
        self.sheet_motion = Some(self.look.tween(motion::IN));
        self.sheet_closing = None;
        self.input = input;
        self.input_sub = input_sub;
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.is_none() || self.sheet_closing.is_some() {
            return;
        }
        self.sheet_closing = Some(self.look.tween(motion::OUT));
        self.sheet_motion = None;
        if self.editing_active() {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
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
        if let Sheet::SaveAs { directory } = sheet {
            if text.is_empty() {
                return;
            }
            let raw = PathBuf::from(&text);
            let path = if raw.is_absolute() {
                raw
            } else {
                directory.join(raw)
            };
            if path.is_dir() {
                self.flash("Enter a file name", cx);
                return;
            }
            match self.doc.save(&path) {
                Ok(()) => {
                    self.last_layout = None;
                    self.layout_key = None;
                    if let Some(parent) = path.parent()
                        && parent != self.browser_dir
                        && parent.is_dir()
                    {
                        self.browser_dir = parent.to_path_buf();
                    }
                    self.browser_scroll = ScrollHandle::new();
                    self.reload_browser(cx);
                    self.close_sheet(window, cx);
                    self.flash("Saved", cx);
                }
                Err(error) => {
                    self.close_sheet(window, cx);
                    self.flash(error, cx);
                }
            }
        }
    }

    // ------------------------------------------------------------ widgets

    fn glyph(&self, glyph: Icon, size: Pixels, tint: Hsla) -> AnyElement {
        icon(glyph, size, tint).into_any_element()
    }

    fn icon_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Icon,
        enabled: bool,
        primary: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let mut button = div()
            .id(id)
            .size(px(38.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(control_fill(&self.look));
        if enabled {
            let (fill, tint) = if primary {
                (self.accent(), solid(self.look.on_accent))
            } else {
                (control_fill(&self.look), self.ink())
            };
            button = button
                .bg(fill)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    on(this, window, cx);
                    cx.notify();
                }))
                .child(self.glyph(glyph, px(19.), tint));
        } else {
            button = button
                .opacity(0.35)
                .child(self.glyph(glyph, px(19.), self.secondary()));
        }
        button
    }

    fn pill(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (fill, tint) = if primary {
            (self.accent(), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.ink())
        };
        let label = label.into();
        div()
            .id(id)
            .h(px(40.))
            .flex_none()
            .px(px(16.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .text_color(tint)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(say(label))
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
            .child(self.icon_button(
                "editor-sheet-close",
                Icon::Close,
                true,
                false,
                cx,
                |this, window, cx| this.close_sheet(window, cx),
            ))
    }

    fn field(&self, input: &Entity<TextInput>) -> Div {
        island_run(&self.look)
            .h(px(46.))
            .px(px(12.))
            .flex()
            .items_center()
            .child(input.clone())
    }

    fn open_file_action(&mut self, _: &OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        self.reload_browser(cx);
        cx.notify();
    }

    fn top_bar(&self, landscape: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let editing = self.screen == Screen::Editor || landscape;
        let has_doc = self.has_document && editing;
        let title: SharedString = if has_doc {
            self.doc.title().into()
        } else {
            say("Text Editor")
        };
        let subtitle: SharedString = if has_doc {
            let (line, column) = self.doc.line_col(self.cursor_offset());
            format!(
                "{} · {} · Ln {}, Col {}",
                self.doc.language.label(),
                if self.doc.is_dirty() {
                    "Edited"
                } else {
                    "Saved"
                },
                line,
                column
            )
            .into()
        } else {
            self.browser_dir.display().to_string().into()
        };
        let mut bar = glass_group(&self.look)
            .id("editor-top")
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.icon_button(
                "editor-back",
                Icon::Back,
                true,
                false,
                cx,
                |this, window, cx| this.go_back(window, cx),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.ink())
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.secondary())
                            .truncate()
                            .child(subtitle),
                    ),
            );
        if has_doc {
            bar = bar
                .child(self.icon_button(
                    "editor-new",
                    Icon::New,
                    true,
                    false,
                    cx,
                    |this, window, cx| this.request_new(window, cx),
                ))
                .child(self.icon_button(
                    "editor-save",
                    Icon::Delivered,
                    true,
                    true,
                    cx,
                    |this, window, cx| this.save_document(window, cx),
                ));
        } else {
            bar = bar.child(self.icon_button(
                "editor-new",
                Icon::New,
                true,
                false,
                cx,
                |this, window, cx| this.request_new(window, cx),
            ));
        }
        bar
    }

    fn continue_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let subtitle: SharedString = format!(
            "{} · {}",
            self.doc.title(),
            if self.doc.is_dirty() {
                "Edited"
            } else {
                "Saved"
            }
        )
        .into();
        div()
            .id("editor-continue")
            .h(px(62.))
            .mx(px(6.))
            .mt(px(6.))
            .mb(px(4.))
            .px(px(12.))
            .rounded(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .bg(color(self.look.accent, 0.14))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.resume_editor(window, cx)))
            .child(self.glyph(Icon::Code, px(20.), self.accent()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.ink())
                            .truncate()
                            .child(say("Continue editing")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.secondary())
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .child(self.glyph(Icon::Chevron, px(16.), self.secondary()))
    }

    fn browser_row(
        &self,
        index: usize,
        entry: &BrowserEntry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_dir = entry.is_dir;
        let language = if is_dir || entry.name == ".." {
            Language::PlainText
        } else {
            Language::detect(&entry.path)
        };
        let subtitle: SharedString = if entry.name == ".." {
            say("Parent folder")
        } else if is_dir {
            say("Folder")
        } else if language == Language::PlainText {
            format_size(entry.size).into()
        } else {
            format!("{} · {}", language.label(), format_size(entry.size)).into()
        };
        let name: SharedString = entry.name.clone().into();
        let glyph = if is_dir {
            Icon::Storage
        } else if language != Language::PlainText {
            Icon::Code
        } else {
            Icon::Read
        };
        let tint = if is_dir {
            self.accent()
        } else {
            self.secondary()
        };
        let hover = control_fill(&self.look);
        div()
            .id(("editor-entry", index))
            .h(px(58.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .hover(|row| row.bg(hover))
            .on_click(
                cx.listener(move |this, _, window, cx| this.activate_entry(index, window, cx)),
            )
            .child(
                div()
                    .size(px(36.))
                    .flex_none()
                    .rounded(px(10.))
                    .bg(control_fill(&self.look))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.glyph(glyph, px(20.), tint)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(self.ink())
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.secondary())
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .child(self.glyph(Icon::Chevron, px(16.), self.secondary()))
    }

    fn empty_browser(&self) -> Div {
        div()
            .py(px(34.))
            .px(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(self.glyph(Icon::Archive, px(30.), self.secondary()))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say("This folder is empty")),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .text_center()
                    .child(say("Tap + to start a new document.")),
            )
    }

    fn browser_island(&self, sidebar: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id("editor-browser-list")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.browser_scroll);
        if self.screen == Screen::Browser && self.has_document {
            list = list.child(self.continue_row(cx));
        }
        if self.browser_entries.is_empty() {
            list = list.child(self.empty_browser());
        } else {
            for (index, entry) in self.browser_entries.iter().enumerate() {
                list = list.child(self.browser_row(index, entry, cx));
            }
        }
        let mut pane = island(&self.look)
            .id("editor-browser")
            .flex()
            .flex_col()
            .overflow_hidden();
        if sidebar {
            let folder: SharedString = self
                .browser_dir
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("/")
                .to_owned()
                .into();
            pane = pane.child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.glyph(Icon::Storage, px(16.), self.accent()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.secondary())
                            .truncate()
                            .child(folder),
                    ),
            );
        }
        pane.child(list)
    }

    fn editor_placeholder(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(24.))
            .child(self.glyph(Icon::Code, px(36.), self.secondary()))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say("No document open")),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .text_center()
                    .child(say("Pick a file from the browser, or start a new one.")),
            )
            .child(self.pill(
                "editor-placeholder-new",
                "New document",
                true,
                cx,
                |this, window, cx| this.request_new(window, cx),
            ))
    }

    fn editor_status(&self) -> Div {
        let (line, column) = self.doc.line_col(self.cursor_offset());
        let dirty = self.doc.is_dirty();
        div()
            .h(px(38.))
            .flex_none()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .border_t(px(0.5))
            .border_color(color(self.look.palette.foreground, 0.10))
            .child(chip(&self.look).child(say(self.doc.language.label())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(self.secondary())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().size(px(6.)).rounded_full().bg(if dirty {
                                self.accent()
                            } else {
                                self.secondary()
                            }))
                            .child(say(if dirty { "Edited" } else { "Saved" })),
                    )
                    .child(say(format!("Ln {line}, Col {column}"))),
            )
    }

    fn editor_pane(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let pane = island(&self.look)
            .id("editor-pane")
            .flex()
            .flex_col()
            .overflow_hidden()
            .min_w(px(0.));
        if !self.has_document {
            return pane.child(self.editor_placeholder(cx));
        }
        let scroll_area = div()
            .id("editor-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .cursor(CursorStyle::IBeam)
            .font(self.mono.clone())
            .text_size(px(EDITOR_TEXT))
            .line_height(px(EDITOR_LINE))
            .text_color(self.ink())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_editor_mouse_down))
            .on_mouse_move(cx.listener(Self::on_editor_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_editor_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_editor_mouse_up))
            .child(EditorElement {
                editor: cx.entity(),
            });
        pane.child(scroll_area).child(self.editor_status())
    }

    fn danger_pill(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = label.into();
        div()
            .id(id)
            .h(px(40.))
            .flex_none()
            .px(px(16.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(solid(DESTRUCTIVE))
            .text_color(solid(0xffffff))
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(say(label))
    }

    fn sheet_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let sheet = self.sheet.clone()?;
        let now = Instant::now();
        let appear = self.sheet_appear(now);
        let handle = div().w_full().flex().justify_center().mb(px(4.)).child(
            div()
                .w(px(36.))
                .h(px(4.))
                .rounded_full()
                .bg(color(self.look.palette.foreground, 0.22)),
        );
        let body = match sheet {
            Sheet::SaveAs { directory } => {
                let directory_text: SharedString =
                    format!("Save in {}", directory.display()).into();
                let mut panel = modal_sheet(&self.look)
                    .id("editor-save-sheet")
                    .px(px(INSET))
                    .pt(px(18.))
                    .pb(px(GESTURE_INSET + INSET))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(handle)
                    .child(self.sheet_header("Save as", cx))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.secondary())
                            .truncate()
                            .child(directory_text),
                    );
                if let Some(input) = &self.input {
                    panel = panel.child(self.field(input)).child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(self.pill(
                                "save-as-cancel",
                                "Cancel",
                                false,
                                cx,
                                |this, window, cx| this.close_sheet(window, cx),
                            ))
                            .child(self.pill(
                                "save-as-confirm",
                                "Save",
                                true,
                                cx,
                                |this, window, cx| this.submit_input(window, cx),
                            )),
                    );
                }
                panel
            }
            Sheet::Discard(pending) => modal_sheet(&self.look)
                .id("editor-discard-sheet")
                .px(px(INSET))
                .pt(px(18.))
                .pb(px(GESTURE_INSET + INSET))
                .flex()
                .flex_col()
                .gap(px(12.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(handle)
                .child(self.sheet_header("Unsaved changes", cx))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(self.ink())
                        .child(say(format!("Discard changes to {}?", self.doc.title()))),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(self.secondary())
                        .child(say("Your edits have not been saved.")),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(self.pill(
                            "discard-cancel",
                            "Cancel",
                            false,
                            cx,
                            |this, window, cx| this.close_sheet(window, cx),
                        ))
                        .child(self.danger_pill(
                            "discard-confirm",
                            "Discard",
                            cx,
                            move |this, window, cx| this.apply_pending(pending.clone(), window, cx),
                        )),
                ),
        };
        let layer = modal_layer(motion::DIM_ALPHA * appear)
            .id("editor-sheet-layer")
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)));
        Some(
            div().id("editor-sheet").absolute().inset_0().child(
                layer.child(
                    div()
                        .relative()
                        .top(px(motion::BOTTOM_TRAVEL * (1.0 - appear)))
                        .opacity(appear)
                        .child(body),
                ),
            ),
        )
    }
}

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let now = Instant::now();
        self.settle_sheet(now);
        drive(window, self.animating(now));

        let (vw, vh) = self.viewport;
        let landscape = self.landscape();
        let content_top = self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP;
        let content_h = (vh - content_top - (GESTURE_INSET + INSET)).max(120.0);
        let content_w = (vw - 2.0 * INSET).max(120.0);
        let page = self.page_motion.map_or(1.0, |tween| tween.progress(now));
        let slide = (1.0 - page) * 18.0;

        let content = if landscape {
            let side_w = ((content_w - ISLAND_GAP) * 0.32).clamp(190.0, 300.0);
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .top(px(content_top))
                .h(px(content_h))
                .opacity(page)
                .flex()
                .flex_row()
                .gap(px(ISLAND_GAP))
                .child(
                    self.browser_island(true, cx)
                        .w(px(side_w))
                        .flex_none()
                        .h_full(),
                )
                .child(self.editor_pane(cx).flex_1().h_full())
        } else {
            let pane: AnyElement = if self.screen == Screen::Editor && self.has_document {
                self.editor_pane(cx).size_full().into_any_element()
            } else {
                self.browser_island(false, cx)
                    .size_full()
                    .into_any_element()
            };
            div()
                .absolute()
                .left(px(INSET + slide))
                .right(px(INSET))
                .top(px(content_top))
                .h(px(content_h))
                .opacity(page)
                .flex()
                .child(pane)
        };

        let top = self.top_bar(landscape, cx);
        let sheet = self.sheet_layer(cx);
        let notice = self.notice.as_ref().and_then(|(text, tween)| {
            let progress = tween.progress(now);
            tween.running(now).then(|| {
                let opacity = ((1.0 - progress) / 0.25).clamp(0.0, 1.0);
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(INSET))
                    .bottom(px(GESTURE_INSET + INSET + 10.0))
                    .flex()
                    .justify_center()
                    .opacity(opacity)
                    .child(
                        island(&self.look)
                            .px(px(14.))
                            .py(px(8.))
                            .text_size(px(13.))
                            .text_color(self.ink())
                            .child(say(text.clone())),
                    )
            })
        });

        let context = if self.sheet.is_some() {
            "TextSheet"
        } else if self.editing_active() {
            "TextEditor"
        } else {
            "TextBrowser"
        };
        let mut root = div()
            .id("text-editor-root")
            .size_full()
            .relative()
            .key_context(context)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::new_doc_action))
            .on_action(cx.listener(Self::open_file_action))
            .on_action(cx.listener(Self::save_action))
            .on_action(cx.listener(Self::save_as_action))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(self.ink())
            .child(content)
            .child(top);
        if let Some(sheet) = sheet {
            root = root.child(sheet);
        }
        if let Some(notice) = notice {
            root = root.child(notice);
        }
        root
    }
}

fn window_options(cx: &App, fullscreen: bool) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
    WindowOptions {
        window_bounds: Some(if fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Text Editor".into()),
            ..Default::default()
        }),
        app_id: Some("io.github.coffeecode3d.Editor".into()),
        ..Default::default()
    }
}

fn main() {
    let fullscreen = std::env::args().skip(1).any(|arg| arg == "--fullscreen");
    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
            ]);
            let editor = Some("TextEditor");
            cx.bind_keys([
                KeyBinding::new("ctrl-s", SaveDocument, editor),
                KeyBinding::new("ctrl-shift-s", SaveAs, editor),
                KeyBinding::new("ctrl-n", NewDocument, editor),
                KeyBinding::new("ctrl-o", OpenFile, editor),
                KeyBinding::new("ctrl-z", Undo, editor),
                KeyBinding::new("ctrl-shift-z", Redo, editor),
                KeyBinding::new("ctrl-y", Redo, editor),
                KeyBinding::new("ctrl-a", SelectAll, editor),
                KeyBinding::new("ctrl-c", Copy, editor),
                KeyBinding::new("ctrl-x", Cut, editor),
                KeyBinding::new("ctrl-v", Paste, editor),
                KeyBinding::new("backspace", Backspace, editor),
                KeyBinding::new("delete", Delete, editor),
                KeyBinding::new("left", Left, editor),
                KeyBinding::new("right", Right, editor),
                KeyBinding::new("up", Up, editor),
                KeyBinding::new("down", Down, editor),
                KeyBinding::new("shift-left", SelectLeft, editor),
                KeyBinding::new("shift-right", SelectRight, editor),
                KeyBinding::new("shift-up", SelectUp, editor),
                KeyBinding::new("shift-down", SelectDown, editor),
                KeyBinding::new("home", Home, editor),
                KeyBinding::new("end", End, editor),
                KeyBinding::new("shift-home", SelectHome, editor),
                KeyBinding::new("shift-end", SelectEnd, editor),
                KeyBinding::new("ctrl-left", WordLeft, editor),
                KeyBinding::new("ctrl-right", WordRight, editor),
                KeyBinding::new("ctrl-shift-left", SelectWordLeft, editor),
                KeyBinding::new("ctrl-shift-right", SelectWordRight, editor),
                KeyBinding::new("ctrl-backspace", DeleteWordLeft, editor),
                KeyBinding::new("ctrl-delete", DeleteWordRight, editor),
                KeyBinding::new("enter", Enter, editor),
                KeyBinding::new("tab", Tab, editor),
            ]);
            denial_look_gpui::input::bind_keys(cx);
            let opened = cx.open_window(window_options(cx, fullscreen), |window, cx| {
                cx.new(|cx| TextEditor::new(window, cx))
            });
            opened.detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
