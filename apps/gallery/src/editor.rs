//! The gallery's built-in image editor: highlighter, pen, shapes, crop,
//! rotation, pinch zoom, undo and saving a copy beside the original.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP};
use denial_look::palette::DESTRUCTIVE;
use denial_look::{INSET, Look, Spring, Tween, motion, springs};
use denial_look_gpui::{
    Icon, color, control_fill, glass_group, modal_layer, modal_sheet, say, solid,
};
use gpui::{
    ClickEvent, Context, DispatchPhase, Div, ElementId, FontWeight, Hsla, LineCap, LineJoin,
    ObjectFit, PathBuilder, PathStyle, Pixels, Point, RenderImage, ScrollHandle, SharedString,
    Stateful, StrokeOptions, TouchDragEvent, TouchPhase, Window, canvas, div, img, point,
    prelude::*, px, rgba,
};

use super::{GalleryApp, Glyph, PAD};
use crate::doc::{self, Doc, HIGHLIGHT_ALPHA, Shape, Tool};
use crate::icons::AppIcon;
use crate::photos::Photo;

/// The context row under the top group.
const CONTEXT_H: f32 = 46.0;
/// Between the top group and the context row, and under the context row.
const TOP_GAP: f32 = 8.0;
const STAGE_GAP: f32 = 8.0;
/// The most the editor opens up on a double tap and the furthest a pinch
/// may zoom.
const DOUBLE_ZOOM: f32 = 2.5;
const ZOOM_MAX: f32 = 8.0;
/// Stroke widths in logical pixels at fit; the highlighter is wider.
const STROKES: [f32; 3] = [2.5, 5.0, 9.0];
const MARKER_WIDTH: f32 = 2.1;
/// Swatches for the pen, highlighter and shapes.
const PALETTE: [u32; 9] = [
    0xFF3B30, 0xFF9500, 0xFFCC00, 0x34C759, 0x00C7BE, 0x007AFF, 0xAF52DE, 0xFF2D95, 0xFFFFFF,
];
/// Undo steps kept.
const HISTORY: usize = 16;
/// How far from a crop handle a finger still catches it.
const HANDLE_REACH: f32 = 28.0;

/// The picture's rectangle in image pixels selected for cropping.
#[derive(Clone, Copy, Debug)]
struct CropRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Clone, Copy, Debug)]
enum CropHandle {
    Move,
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
    Top,
    Bottom,
    Left,
    Right,
}

/// A finger on the stage.
enum Gesture {
    Draw { shape: Shape },
    Pan {
        start: (f32, f32),
        pan: (f32, f32),
    },
    Crop {
        handle: CropHandle,
        start: (f32, f32),
        rect: CropRect,
    },
}

/// Where everything sits on screen for this frame's viewport.
#[derive(Clone, Copy)]
struct Layout {
    width: f32,
    stage_top: f32,
    stage_h: f32,
    fit: f32,
    iw: f32,
    ih: f32,
}

impl Layout {
    fn center(&self) -> (f32, f32) {
        (self.width * 0.5, self.stage_top + self.stage_h * 0.5)
    }

    fn scale(&self, zoom: f32) -> f32 {
        self.fit * zoom
    }

    fn to_image(&self, x: f32, y: f32, zoom: f32, pan: (f32, f32)) -> (f32, f32) {
        let scale = self.scale(zoom).max(0.0001);
        let (cx, cy) = self.center();
        (
            (x - cx - pan.0) / scale + self.iw * 0.5,
            (y - cy - pan.1) / scale + self.ih * 0.5,
        )
    }

    fn clamp_pan(&self, pan: (f32, f32), zoom: f32) -> (f32, f32) {
        let scale = self.scale(zoom);
        let max_x = ((self.iw * scale - self.width) * 0.5).max(0.0);
        let max_y = ((self.ih * scale - self.stage_h) * 0.5).max(0.0);
        (pan.0.clamp(-max_x, max_x), pan.1.clamp(-max_y, max_y))
    }
}

/// An open picture being edited.
pub(super) struct Editor {
    source: PathBuf,
    name: SharedString,
    doc: Doc,
    tool: Tool,
    /// Index into `PALETTE`.
    color: usize,
    /// Index into `STROKES`.
    stroke: usize,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    dirty: bool,
    /// Bumped by every change; a save only clears `dirty` if it still
    /// matches when the write finishes.
    rev: u64,
    saving: bool,
    preview: Arc<RenderImage>,
    zoom: Spring,
    pan_x: Spring,
    pan_y: Spring,
    gesture: Option<Gesture>,
    crop: Option<CropRect>,
    notice: Option<(SharedString, Instant, bool)>,
    discard_open: bool,
    discard_overlay: Option<Tween>,
    discard_closing: Option<Tween>,
    colors_scroll: ScrollHandle,
    tools_scroll: ScrollHandle,
}

impl Editor {
    fn open(photo: &Photo, look: &Look) -> Result<Self, String> {
        let doc = Doc::load(&photo.path)?;
        let preview = build_preview(&doc);
        Ok(Self {
            source: photo.path.clone(),
            name: photo.name.clone().into(),
            doc,
            tool: Tool::Pen,
            color: 0,
            stroke: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            rev: 0,
            saving: false,
            preview,
            zoom: look.spring(springs::SETTLE, 1.0),
            pan_x: look.spring(springs::SETTLE, 0.0),
            pan_y: look.spring(springs::SETTLE, 0.0),
            gesture: None,
            crop: None,
            notice: None,
            discard_open: false,
            discard_overlay: None,
            discard_closing: None,
            colors_scroll: ScrollHandle::new(),
            tools_scroll: ScrollHandle::new(),
        })
    }

    fn dims(&self) -> (f32, f32) {
        let (w, h) = self.doc.base.dimensions();
        (w as f32, h as f32)
    }

    fn push_undo(&mut self) {
        self.undo.push(self.doc.clone());
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn rebuild_preview(&mut self) {
        self.preview = build_preview(&self.doc);
    }

    fn reset_view(&mut self, now: Instant) {
        self.zoom.set_target(1.0, now);
        self.pan_x.set_target(0.0, now);
        self.pan_y.set_target(0.0, now);
    }

    fn value_color(&self) -> [u8; 4] {
        let rgb = PALETTE.get(self.color).copied().unwrap_or(PALETTE[0]);
        let alpha = if self.tool == Tool::Marker {
            (HIGHLIGHT_ALPHA * 255.0).round() as u8
        } else {
            255
        };
        [
            ((rgb >> 16) & 0xff) as u8,
            ((rgb >> 8) & 0xff) as u8,
            (rgb & 0xff) as u8,
            alpha,
        ]
    }

    fn value_width(&self, fit: f32) -> f32 {
        let lp = STROKES.get(self.stroke).copied().unwrap_or(5.0)
            * if self.tool == Tool::Marker {
                MARKER_WIDTH
            } else {
                1.0
            };
        lp / fit.max(0.0001)
    }
}

fn build_preview(doc: &Doc) -> Arc<RenderImage> {
    let mut flat = doc.flatten();
    // GPUI's image pipeline takes BGRA.
    for pixel in flat.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(flat)]))
}

fn crop_screen_rect(
    layout: &Layout,
    rect: CropRect,
    zoom: f32,
    pan: (f32, f32),
) -> (f32, f32, f32, f32) {
    let scale = layout.scale(zoom);
    let (cx, cy) = layout.center();
    let x0 = cx + pan.0 + (rect.x - layout.iw * 0.5) * scale;
    let y0 = cy + pan.1 + (rect.y - layout.ih * 0.5) * scale;
    (x0, y0, x0 + rect.w * scale, y0 + rect.h * scale)
}

fn hit_crop_handle(pos: (f32, f32), x0: f32, y0: f32, x1: f32, y1: f32) -> Option<CropHandle> {
    let near = |hx: f32, hy: f32, reach: f32| {
        ((pos.0 - hx).powi(2) + (pos.1 - hy).powi(2)).sqrt() <= reach
    };
    let mx = (x0 + x1) * 0.5;
    let my = (y0 + y1) * 0.5;
    if near(x0, y0, HANDLE_REACH) {
        Some(CropHandle::TopLeft)
    } else if near(x1, y0, HANDLE_REACH) {
        Some(CropHandle::TopRight)
    } else if near(x1, y1, HANDLE_REACH) {
        Some(CropHandle::BottomRight)
    } else if near(x0, y1, HANDLE_REACH) {
        Some(CropHandle::BottomLeft)
    } else if near(mx, y0, HANDLE_REACH - 4.0) {
        Some(CropHandle::Top)
    } else if near(mx, y1, HANDLE_REACH - 4.0) {
        Some(CropHandle::Bottom)
    } else if near(x0, my, HANDLE_REACH - 4.0) {
        Some(CropHandle::Left)
    } else if near(x1, my, HANDLE_REACH - 4.0) {
        Some(CropHandle::Right)
    } else if pos.0 >= x0 && pos.0 <= x1 && pos.1 >= y0 && pos.1 <= y1 {
        Some(CropHandle::Move)
    } else {
        None
    }
}

fn drag_crop(
    rect: CropRect,
    handle: CropHandle,
    dx: f32,
    dy: f32,
    iw: f32,
    ih: f32,
    min: f32,
) -> CropRect {
    if matches!(handle, CropHandle::Move) {
        let x = (rect.x + dx).clamp(0.0, (iw - rect.w).max(0.0));
        let y = (rect.y + dy).clamp(0.0, (ih - rect.h).max(0.0));
        return CropRect { x, y, ..rect };
    }
    let mut x0 = rect.x;
    let mut y0 = rect.y;
    let mut x1 = rect.x + rect.w;
    let mut y1 = rect.y + rect.h;
    let min_x = min.min(iw.max(1.0));
    let min_y = min.min(ih.max(1.0));
    let left = matches!(
        handle,
        CropHandle::TopLeft | CropHandle::BottomLeft | CropHandle::Left
    );
    let right = matches!(
        handle,
        CropHandle::TopRight | CropHandle::BottomRight | CropHandle::Right
    );
    let top = matches!(
        handle,
        CropHandle::TopLeft | CropHandle::TopRight | CropHandle::Top
    );
    let bottom = matches!(
        handle,
        CropHandle::BottomLeft | CropHandle::BottomRight | CropHandle::Bottom
    );
    if left {
        x0 = (x0 + dx).clamp(0.0, (x1 - min_x).max(0.0));
    }
    if right {
        x1 = (x1 + dx).clamp((x0 + min_x).min(iw), iw);
    }
    if top {
        y0 = (y0 + dy).clamp(0.0, (y1 - min_y).max(0.0));
    }
    if bottom {
        y1 = (y1 + dy).clamp((y0 + min_y).min(ih), ih);
    }
    CropRect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

fn shape_span(shape: &Shape) -> f32 {
    match shape {
        Shape::Stroke { points, .. } => {
            let Some(&(fx, fy)) = points.first() else {
                return 0.0;
            };
            points
                .iter()
                .map(|&(x, y)| ((x - fx).powi(2) + (y - fy).powi(2)).sqrt())
                .fold(0.0, f32::max)
        }
        Shape::Rect { from, to, .. }
        | Shape::Ellipse { from, to, .. }
        | Shape::Arrow { from, to, .. } => {
            ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt()
        }
    }
}

impl GalleryApp {
    fn editor_layout(&self) -> Option<Layout> {
        let ed = self.editor.as_ref()?;
        let (w, h) = self.viewport;
        let stage_top = self.status_top + INSET + GROUP_HEIGHT + TOP_GAP + CONTEXT_H + STAGE_GAP;
        let stage_bottom = h - (GESTURE_INSET + INSET + GROUP_HEIGHT + STAGE_GAP);
        let stage_h = (stage_bottom - stage_top).max(1.0);
        let (iw, ih) = ed.dims();
        let fit = ((w - 28.0).max(1.0) / iw.max(1.0)).min((stage_h - 28.0).max(1.0) / ih.max(1.0));
        Some(Layout {
            width: w,
            stage_top,
            stage_h,
            fit,
            iw,
            ih,
        })
    }

    pub(super) fn open_editor(&mut self, photo: Photo, cx: &mut Context<Self>) {
        if self.editor.is_some() || self.sheet_open() {
            return;
        }
        match Editor::open(&photo, &self.look) {
            Ok(ed) => {
                self.editor = Some(ed);
                self.info = None;
                self.confirm_trash = false;
                self.overlay = None;
                self.closing = None;
                self.press = None;
                cx.notify();
            }
            Err(error) => self.flash(format!("Couldn't edit: {error}"), cx),
        }
    }

    pub(super) fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.editor.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn editor_back(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        let discard_open = ed.discard_open;
        let discard_closing = ed.discard_closing.is_some();
        let crop = ed.crop.is_some();
        let dirty = ed.dirty;
        if discard_open {
            if !discard_closing {
                self.editor_close_discard(cx);
            }
            return;
        }
        if discard_closing {
            return;
        }
        if crop {
            self.editor_cancel_crop(cx);
            return;
        }
        if dirty {
            let tween = self.look.tween(motion::IN);
            if let Some(ed) = self.editor.as_mut() {
                ed.discard_open = true;
                ed.discard_overlay = Some(tween);
                ed.discard_closing = None;
                ed.gesture = None;
            }
            cx.notify();
            return;
        }
        self.close_editor(cx);
    }

    fn editor_close_discard(&mut self, cx: &mut Context<Self>) {
        let should = self
            .editor
            .as_ref()
            .is_some_and(|ed| ed.discard_open && ed.discard_closing.is_none());
        if !should {
            return;
        }
        let closing = self.look.tween(motion::OUT);
        if let Some(ed) = self.editor.as_mut() {
            ed.discard_closing = Some(closing);
            ed.discard_overlay = None;
        }
        cx.notify();
    }

    fn editor_discard(&mut self, cx: &mut Context<Self>) {
        self.close_editor(cx);
    }

    fn editor_set_notice(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let text = text.into();
        if let Some(ed) = self.editor.as_mut() {
            ed.notice = Some((text.clone(), Instant::now(), error));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                if let Some(ed) = this.editor.as_mut()
                    && ed.notice.as_ref().is_some_and(|(shown, _, _)| *shown == text)
                {
                    ed.notice = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn editor_select_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.discard_open || ed.discard_closing.is_some() {
            return;
        }
        if tool == Tool::Crop {
            if ed.tool == Tool::Crop && ed.crop.is_some() {
                return;
            }
            let (iw, ih) = ed.dims();
            ed.crop = Some(CropRect {
                x: 0.0,
                y: 0.0,
                w: iw,
                h: ih,
            });
            ed.tool = Tool::Crop;
        } else {
            ed.crop = None;
            ed.tool = tool;
        }
        ed.gesture = None;
        cx.notify();
    }

    fn editor_set_color(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.as_mut() {
            ed.color = index.min(PALETTE.len() - 1);
            cx.notify();
        }
    }

    fn editor_set_stroke(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.as_mut() {
            ed.stroke = index.min(STROKES.len() - 1);
            cx.notify();
        }
    }

    fn editor_undo(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.crop.is_some() || ed.discard_open {
            return;
        }
        let Some(previous) = ed.undo.pop() else {
            return;
        };
        let current = std::mem::replace(&mut ed.doc, previous);
        ed.redo.push(current);
        if ed.redo.len() > HISTORY {
            ed.redo.remove(0);
        }
        ed.rebuild_preview();
        ed.rev += 1;
        ed.dirty = true;
        ed.gesture = None;
        cx.notify();
    }

    fn editor_redo(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.crop.is_some() || ed.discard_open {
            return;
        }
        let Some(next) = ed.redo.pop() else {
            return;
        };
        let current = std::mem::replace(&mut ed.doc, next);
        ed.undo.push(current);
        if ed.undo.len() > HISTORY {
            ed.undo.remove(0);
        }
        ed.rebuild_preview();
        ed.rev += 1;
        ed.dirty = true;
        ed.gesture = None;
        cx.notify();
    }

    fn editor_cancel_crop(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.as_mut() {
            ed.crop = None;
            ed.tool = Tool::Pen;
            ed.gesture = None;
            cx.notify();
        }
    }

    fn editor_apply_crop(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.discard_open || ed.discard_closing.is_some() {
            return;
        }
        let Some(rect) = ed.crop.take() else {
            return;
        };
        if rect.w < 1.0 || rect.h < 1.0 {
            ed.tool = Tool::Pen;
            cx.notify();
            return;
        }
        ed.push_undo();
        ed.doc.crop(rect.x, rect.y, rect.w, rect.h);
        ed.rebuild_preview();
        ed.rev += 1;
        ed.dirty = true;
        ed.tool = Tool::Pen;
        ed.gesture = None;
        ed.reset_view(now);
        cx.notify();
    }

    fn editor_rotate(&mut self, clockwise: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.crop.is_some() || ed.tool == Tool::Crop || ed.discard_open {
            return;
        }
        ed.push_undo();
        ed.doc.rotate(clockwise);
        ed.rebuild_preview();
        ed.rev += 1;
        ed.dirty = true;
        ed.gesture = None;
        ed.reset_view(now);
        cx.notify();
    }

    fn editor_save(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if ed.saving || ed.crop.is_some() || ed.discard_open {
            return;
        }
        ed.saving = true;
        let snapshot = ed.doc.clone();
        let path = doc::export_path(&ed.source);
        let rev = ed.rev;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let path_for_task = path.clone();
            let result = cx
                .background_spawn(async move {
                    let flat = snapshot.flatten();
                    doc::save_image(&flat, &path_for_task)?;
                    Ok::<PathBuf, String>(path_for_task)
                })
                .await;
            this.update(cx, |this, cx| {
                let saving_rev = match this.editor.as_mut() {
                    Some(ed) => {
                        ed.saving = false;
                        Some(ed.rev)
                    }
                    None => None,
                };
                match result {
                    Ok(path) => {
                        if let Some(ed) = this.editor.as_mut()
                            && saving_rev == Some(rev)
                        {
                            ed.dirty = false;
                        }
                        let name = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("copy")
                            .to_owned();
                        this.editor_set_notice(format!("Saved {name}"), false, cx);
                        this.scan(cx);
                    }
                    Err(error) => {
                        this.editor_set_notice(format!("Couldn't save: {error}"), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn editor_advance(&mut self, now: Instant) {
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        ed.zoom.advance(now);
        ed.pan_x.advance(now);
        ed.pan_y.advance(now);
        if ed.discard_closing.is_some_and(|tween| !tween.running(now)) {
            ed.discard_closing = None;
            ed.discard_overlay = None;
            ed.discard_open = false;
        }
        if ed.discard_overlay.is_some_and(|tween| !tween.running(now)) {
            ed.discard_overlay = None;
        }
    }

    pub(super) fn editor_animating(&self, now: Instant) -> bool {
        let Some(ed) = self.editor.as_ref() else {
            return false;
        };
        !ed.zoom.at_rest()
            || !ed.pan_x.at_rest()
            || !ed.pan_y.at_rest()
            || ed.discard_overlay.is_some_and(|tween| tween.running(now))
            || ed.discard_closing.is_some_and(|tween| tween.running(now))
    }

    // -------------------------------------------------------- gestures

    fn editor_pinch(
        &mut self,
        delta: f32,
        position: Point<Pixels>,
        phase: TouchPhase,
        cx: &mut Context<Self>,
    ) {
        let blocked = self
            .editor
            .as_ref()
            .is_none_or(|ed| ed.discard_open || ed.discard_closing.is_some());
        if blocked {
            return;
        }
        let Some(layout) = self.editor_layout() else {
            return;
        };
        let now = Instant::now();
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        if phase == TouchPhase::Started {
            ed.gesture = None;
        }
        let z0 = ed.zoom.target().clamp(1.0, ZOOM_MAX);
        let z1 = (z0 * (1.0 + delta)).clamp(1.0, ZOOM_MAX);
        if (z1 - z0).abs() < 1e-5 {
            return;
        }
        let (cx0, cy0) = layout.center();
        let px_off = f32::from(position.x) - cx0;
        let py_off = f32::from(position.y) - cy0;
        let s0 = layout.scale(z0).max(0.0001);
        let qx = (px_off - ed.pan_x.target()) / s0;
        let qy = (py_off - ed.pan_y.target()) / s0;
        let s1 = layout.scale(z1);
        let pan = layout.clamp_pan((px_off - qx * s1, py_off - qy * s1), z1);
        ed.zoom.set_target(z1, now);
        ed.pan_x.set_target(pan.0, now);
        ed.pan_y.set_target(pan.1, now);
        cx.notify();
    }

    fn editor_stage_tap(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        if event.click_count() < 2 {
            return;
        }
        let blocked = self
            .editor
            .as_ref()
            .is_none_or(|ed| ed.discard_open || ed.discard_closing.is_some());
        if blocked {
            return;
        }
        let Some(layout) = self.editor_layout() else {
            return;
        };
        let now = Instant::now();
        let pos = event.position();
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        let z0 = ed.zoom.target().clamp(1.0, ZOOM_MAX);
        let z1 = if z0 > 1.05 { 1.0 } else { DOUBLE_ZOOM };
        let (cx0, cy0) = layout.center();
        let px_off = f32::from(pos.x) - cx0;
        let py_off = f32::from(pos.y) - cy0;
        let s0 = layout.scale(z0).max(0.0001);
        let qx = (px_off - ed.pan_x.target()) / s0;
        let qy = (py_off - ed.pan_y.target()) / s0;
        let s1 = layout.scale(z1);
        let pan = layout.clamp_pan((px_off - qx * s1, py_off - qy * s1), z1);
        ed.zoom.set_target(z1, now);
        ed.pan_x.set_target(pan.0, now);
        ed.pan_y.set_target(pan.1, now);
        ed.gesture = None;
        cx.notify();
    }

    fn editor_touch_start(&mut self, event: &TouchDragEvent) -> bool {
        let Some(layout) = self.editor_layout() else {
            return false;
        };
        let sx = f32::from(event.start_position.x);
        let sy = f32::from(event.start_position.y);
        if sy < layout.stage_top
            || sy > layout.stage_top + layout.stage_h
            || sx < 0.0
            || sx > layout.width
        {
            return false;
        }
        let Some(ed) = self.editor.as_mut() else {
            return false;
        };
        if ed.discard_open || ed.discard_closing.is_some() {
            return false;
        }
        let zoom = ed.zoom.value();
        let pan = (ed.pan_x.value(), ed.pan_y.value());
        if ed.tool == Tool::Crop {
            let Some(rect) = ed.crop else {
                return false;
            };
            let (x0, y0, x1, y1) = crop_screen_rect(&layout, rect, zoom, pan);
            let Some(handle) = hit_crop_handle((sx, sy), x0, y0, x1, y1) else {
                return false;
            };
            ed.gesture = Some(Gesture::Crop {
                handle,
                start: (sx, sy),
                rect,
            });
            return true;
        }
        if ed.tool == Tool::Pan {
            ed.gesture = Some(Gesture::Pan {
                start: (sx, sy),
                pan: (ed.pan_x.target(), ed.pan_y.target()),
            });
            return true;
        }
        if ed.tool.draws() {
            let (u, v) = layout.to_image(sx, sy, zoom, pan);
            if u < 0.0 || v < 0.0 || u > layout.iw || v > layout.ih {
                return false;
            }
            let u = u.clamp(0.0, layout.iw);
            let v = v.clamp(0.0, layout.ih);
            let shape_color = ed.value_color();
            let width = ed.value_width(layout.fit);
            let shape = match ed.tool {
                Tool::Marker | Tool::Pen => Shape::Stroke {
                    points: vec![(u, v)],
                    color: shape_color,
                    width,
                },
                Tool::Rect => Shape::Rect {
                    from: (u, v),
                    to: (u, v),
                    color: shape_color,
                    width,
                },
                Tool::Ellipse => Shape::Ellipse {
                    from: (u, v),
                    to: (u, v),
                    color: shape_color,
                    width,
                },
                Tool::Arrow => Shape::Arrow {
                    from: (u, v),
                    to: (u, v),
                    color: shape_color,
                    width,
                },
                Tool::Pan | Tool::Crop => return false,
            };
            ed.gesture = Some(Gesture::Draw { shape });
            return true;
        }
        false
    }

    fn editor_touch_move(&mut self, event: &TouchDragEvent, cx: &mut Context<Self>) {
        let Some(layout) = self.editor_layout() else {
            return;
        };
        let now = Instant::now();
        let sx = f32::from(event.position.x);
        let sy = f32::from(event.position.y);
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        match event.phase {
            TouchPhase::Moved => {
                let zoom = ed.zoom.value();
                let pan = (ed.pan_x.value(), ed.pan_y.value());
                let Some(gesture) = ed.gesture.as_mut() else {
                    return;
                };
                match gesture {
                    Gesture::Draw { shape } => {
                        let (u, v) = layout.to_image(sx, sy, zoom, pan);
                        let u = u.clamp(0.0, layout.iw);
                        let v = v.clamp(0.0, layout.ih);
                        match shape {
                            Shape::Stroke { points, .. } => {
                                let step = 1.5 / layout.scale(zoom).max(0.01);
                                let far = points.last().is_none_or(|&(lu, lv)| {
                                    ((u - lu).powi(2) + (v - lv).powi(2)).sqrt() >= step
                                });
                                if far {
                                    points.push((u, v));
                                }
                            }
                            Shape::Rect { to, .. }
                            | Shape::Ellipse { to, .. }
                            | Shape::Arrow { to, .. } => {
                                *to = (u, v);
                            }
                        }
                        cx.notify();
                    }
                    Gesture::Pan { start, pan: base } => {
                        let next = layout.clamp_pan(
                            (base.0 + sx - start.0, base.1 + sy - start.1),
                            ed.zoom.target(),
                        );
                        ed.pan_x.set_target(next.0, now);
                        ed.pan_y.set_target(next.1, now);
                        cx.notify();
                    }
                    Gesture::Crop {
                        handle,
                        start,
                        rect,
                    } => {
                        let scale = layout.scale(zoom).max(0.0001);
                        let dx = (sx - start.0) / scale;
                        let dy = (sy - start.1) / scale;
                        let next = drag_crop(
                            *rect,
                            *handle,
                            dx,
                            dy,
                            layout.iw,
                            layout.ih,
                            24.0 / scale,
                        );
                        ed.crop = Some(next);
                        cx.notify();
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(gesture) = ed.gesture.take() else {
                    return;
                };
                let cancelled = event.phase == TouchPhase::Cancelled;
                match gesture {
                    Gesture::Draw { shape } => {
                        if cancelled {
                            cx.notify();
                            return;
                        }
                        let scale = layout.scale(ed.zoom.value()).max(0.01);
                        if shape_span(&shape) >= 2.0 / scale {
                            ed.push_undo();
                            ed.doc.shapes.push(shape);
                            ed.rev += 1;
                            ed.dirty = true;
                            ed.rebuild_preview();
                        }
                    }
                    Gesture::Pan { .. } => {}
                    Gesture::Crop { rect, .. } => {
                        if cancelled {
                            ed.crop = Some(rect);
                        }
                    }
                }
                cx.notify();
            }
            TouchPhase::Started => {}
        }
    }
}

// ------------------------------------------------------------ painting

/// Where the picture sits in the window this frame, for drawing marks and
/// hit-testing them, in logical pixels.
#[derive(Clone, Copy)]
struct View {
    width: f32,
    stage_top: f32,
    stage_h: f32,
    cx: f32,
    cy: f32,
    pan_x: f32,
    pan_y: f32,
    scale: f32,
    iw: f32,
    ih: f32,
}

impl View {
    fn point(&self, p: (f32, f32)) -> Point<Pixels> {
        point(
            px(self.cx + self.pan_x + (p.0 - self.iw * 0.5) * self.scale),
            px(self.cy + self.pan_y + (p.1 - self.ih * 0.5) * self.scale),
        )
    }

    fn stage_bottom(&self) -> f32 {
        self.stage_top + self.stage_h
    }
}

fn color4(color: [u8; 4]) -> Hsla {
    rgba(u32::from_be_bytes(color)).into()
}

fn fill_polygon(window: &mut Window, points: &[Point<Pixels>], color: Hsla) {
    if points.len() < 3 {
        return;
    }
    let mut builder = PathBuilder::fill();
    builder.add_polygon(points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn fill_circle(window: &mut Window, center: Point<Pixels>, radius: f32, color: Hsla) {
    if radius <= 0.0 {
        return;
    }
    let cx = f32::from(center.x);
    let cy = f32::from(center.y);
    let count = (radius * 2.0).clamp(16.0, 48.0) as usize;
    let points: Vec<Point<Pixels>> = (0..count)
        .map(|index| {
            let angle = index as f32 / count as f32 * std::f32::consts::TAU;
            point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()))
        })
        .collect();
    fill_polygon(window, &points, color);
}

fn fill_rect(window: &mut Window, x0: f32, y0: f32, x1: f32, y1: f32, color: Hsla) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let points = [
        point(px(x0), px(y0)),
        point(px(x1), px(y0)),
        point(px(x1), px(y1)),
        point(px(x0), px(y1)),
    ];
    fill_polygon(window, &points, color);
}

fn stroke_polyline(
    window: &mut Window,
    points: &[Point<Pixels>],
    closed: bool,
    width: f32,
    color: Hsla,
) {
    if points.is_empty() || width <= 0.0 {
        return;
    }
    let first = points[0];
    let degenerate = points.iter().all(|p| {
        (f32::from(p.x) - f32::from(first.x)).abs() < 0.01
            && (f32::from(p.y) - f32::from(first.y)).abs() < 0.01
    });
    if points.len() == 1 || degenerate {
        fill_circle(window, first, width * 0.5, color);
        return;
    }
    let mut builder = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }));
    builder.move_to(points[0]);
    for point in &points[1..] {
        builder.line_to(*point);
    }
    if closed {
        builder.close();
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint_shape(window: &mut Window, shape: &Shape, view: &View) {
    let color = color4(shape.color());
    let width = (shape.width() * view.scale).max(0.5);
    match shape {
        Shape::Stroke { points, .. } => {
            let points: Vec<Point<Pixels>> = points.iter().map(|p| view.point(*p)).collect();
            stroke_polyline(window, &points, false, width, color);
        }
        Shape::Rect { from, to, .. } => {
            let x0 = from.0.min(to.0);
            let x1 = from.0.max(to.0);
            let y0 = from.1.min(to.1);
            let y1 = from.1.max(to.1);
            let points = [
                view.point((x0, y0)),
                view.point((x1, y0)),
                view.point((x1, y1)),
                view.point((x0, y1)),
            ];
            stroke_polyline(window, &points, true, width, color);
        }
        Shape::Ellipse { from, to, .. } => {
            let points: Vec<Point<Pixels>> = doc::ellipse_points(*from, *to)
                .into_iter()
                .map(|p| view.point(p))
                .collect();
            stroke_polyline(window, &points, true, width, color);
        }
        Shape::Arrow { from, to, .. } => {
            let stroke = shape.width();
            for line in doc::arrow_polylines(*from, *to, stroke) {
                let points: Vec<Point<Pixels>> =
                    line.into_iter().map(|p| view.point(p)).collect();
                stroke_polyline(window, &points, false, width, color);
            }
        }
    }
}

fn paint_crop_overlay(window: &mut Window, rect: CropRect, view: &View, accent: Hsla) {
    let a = view.point((rect.x, rect.y));
    let b = view.point((rect.x + rect.w, rect.y + rect.h));
    let x0 = f32::from(a.x);
    let y0 = f32::from(a.y);
    let x1 = f32::from(b.x);
    let y1 = f32::from(b.y);
    let top = view.stage_top;
    let bottom = view.stage_bottom();
    let dim = color(0x000000, 0.55);
    fill_rect(window, 0.0, top, view.width, y0.max(top), dim);
    fill_rect(window, 0.0, y1.min(bottom), view.width, bottom, dim);
    fill_rect(window, 0.0, y0.max(top), x0, y1.min(bottom), dim);
    fill_rect(window, x1, y0.max(top), view.width, y1.min(bottom), dim);

    let border = [
        point(px(x0), px(y0)),
        point(px(x1), px(y0)),
        point(px(x1), px(y1)),
        point(px(x0), px(y1)),
    ];
    stroke_polyline(window, &border, true, 2.5, accent);
    let grid = color(0xFFFFFF, 0.52);
    for i in 1..3 {
        let t = i as f32 / 3.0;
        let gx = x0 + (x1 - x0) * t;
        let gy = y0 + (y1 - y0) * t;
        stroke_polyline(
            window,
            &[point(px(gx), px(y0)), point(px(gx), px(y1))],
            false,
            1.0,
            grid,
        );
        stroke_polyline(
            window,
            &[point(px(x0), px(gy)), point(px(x1), px(gy))],
            false,
            1.0,
            grid,
        );
    }
    let white = color(0xFFFFFF, 0.96);
    for corner in [
        point(px(x0), px(y0)),
        point(px(x1), px(y0)),
        point(px(x1), px(y1)),
        point(px(x0), px(y1)),
    ] {
        fill_circle(window, corner, 11.0, accent);
        let cx = f32::from(corner.x);
        let cy = f32::from(corner.y);
        let ring: Vec<Point<Pixels>> = (0..24)
            .map(|index| {
                let angle = index as f32 / 24.0 * std::f32::consts::TAU;
                point(
                    px(cx + 11.0 * angle.cos()),
                    px(cy + 11.0 * angle.sin()),
                )
            })
            .collect();
        stroke_polyline(window, &ring, true, 2.0, white);
    }
    let mx = (x0 + x1) * 0.5;
    let my = (y0 + y1) * 0.5;
    for points in [
        [point(px(mx - 13.0), px(y0)), point(px(mx + 13.0), px(y0))],
        [point(px(mx - 13.0), px(y1)), point(px(mx + 13.0), px(y1))],
        [point(px(x0), px(my - 13.0)), point(px(x0), px(my + 13.0))],
        [point(px(x1), px(my - 13.0)), point(px(x1), px(my + 13.0))],
    ] {
        stroke_polyline(window, &points, false, 7.0, white);
    }
}

// --------------------------------------------------------------- layer

impl GalleryApp {
    fn editor_round_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Glyph,
        enabled: bool,
        accent: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (fill, ink) = if accent {
            (self.accent(), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.ink())
        };
        let mut button = div()
            .id(id)
            .size(px(40.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .child(self.glyph(glyph, px(20.), if enabled { ink } else { self.secondary() }));
        if enabled {
            button = button.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }));
        } else {
            button = button.opacity(0.4);
        }
        button
    }

    fn editor_destructive_pill(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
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
            .bg(solid(DESTRUCTIVE))
            .text_color(solid(0xFFFFFF))
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.editor_discard(cx)))
            .child(say(label))
    }

    pub(super) fn editor_layer(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let layout = self.editor_layout()?;
        let now = Instant::now();
        let (
            name,
            tool,
            color_index,
            stroke_index,
            undo_len,
            redo_len,
            saving,
            notice,
            crop,
            preview,
            view,
            shapes,
            colors_scroll,
            tools_scroll,
            discard_shown,
            discard_appear,
        ) = {
            let ed = self.editor.as_ref()?;
            let scale = layout.fit * ed.zoom.value();
            let (cx0, cy0) = layout.center();
            // Committed marks are baked into the preview; only the mark
            // still under the finger is painted over it.
            let mut shapes = Vec::new();
            if let Some(Gesture::Draw { shape }) = &ed.gesture {
                shapes.push(shape.clone());
            }
            let (discard_shown, discard_appear) = if let Some(closing) = ed.discard_closing {
                (true, 1.0 - closing.progress(now))
            } else if let Some(open) = ed.discard_overlay {
                (true, open.progress(now))
            } else {
                (ed.discard_open, 1.0)
            };
            (
                ed.name.clone(),
                ed.tool,
                ed.color,
                ed.stroke,
                ed.undo.len(),
                ed.redo.len(),
                ed.saving,
                ed.notice.clone(),
                ed.crop,
                ed.preview.clone(),
                View {
                    width: layout.width,
                    stage_top: layout.stage_top,
                    stage_h: layout.stage_h,
                    cx: cx0,
                    cy: cy0,
                    pan_x: ed.pan_x.value(),
                    pan_y: ed.pan_y.value(),
                    scale,
                    iw: layout.iw,
                    ih: layout.ih,
                },
                shapes,
                ed.colors_scroll.clone(),
                ed.tools_scroll.clone(),
                discard_shown,
                discard_appear.clamp(0.0, 1.0),
            )
        };

        let img_w = layout.iw * view.scale;
        let img_h = layout.ih * view.scale;
        let img_left = view.cx + view.pan_x - img_w * 0.5;
        let img_top = view.cy + view.pan_y - img_h * 0.5 - layout.stage_top;
        let preview = img(preview)
            .absolute()
            .left(px(img_left))
            .top(px(img_top))
            .w(px(img_w))
            .h(px(img_h))
            .object_fit(ObjectFit::Fill)
            .into_any_element();

        let entity = cx.entity();
        let accent = self.accent();
        let crop_overlay = if tool == Tool::Crop { crop } else { None };
        let view_for_paint = view;
        let shapes_for_paint = shapes;
        let handle = entity.downgrade();
        let overlay = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                for shape in &shapes_for_paint {
                    paint_shape(window, shape, &view_for_paint);
                }
                if let Some(rect) = crop_overlay {
                    paint_crop_overlay(window, rect, &view_for_paint, accent);
                }
                let handle = handle.clone();
                window.on_mouse_event(
                    move |event: &TouchDragEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        if event.phase == TouchPhase::Started {
                            let claimed = handle
                                .update(cx, |this, _| this.editor_touch_start(event))
                                .unwrap_or(false);
                            if claimed {
                                window.prevent_default();
                            }
                        } else {
                            let _ =
                                handle.update(cx, |this, cx| this.editor_touch_move(event, cx));
                        }
                    },
                );
            },
        )
        .absolute()
        .inset_0();

        let stage = div()
            .id("editor-stage")
            .absolute()
            .left_0()
            .right_0()
            .top(px(layout.stage_top))
            .h(px(layout.stage_h))
            .overflow_hidden()
            .on_click(cx.listener(|this, event, _, cx| this.editor_stage_tap(event, cx)))
            .child(preview)
            .child(overlay);

        let (subtitle, subtitle_color): (SharedString, Hsla) = if let Some((text, _, is_error)) =
            &notice
        {
            (
                text.clone(),
                if *is_error {
                    self.error_color()
                } else {
                    self.accent()
                },
            )
        } else if saving {
            ("Saving…".into(), self.accent())
        } else if crop.is_some() {
            (say("Drag corners to crop"), self.secondary())
        } else {
            let text: SharedString = match tool {
                Tool::Marker => say("Marker"),
                Tool::Pen => say("Pen"),
                Tool::Rect => say("Rectangle"),
                Tool::Ellipse => say("Ellipse"),
                Tool::Arrow => say("Arrow"),
                Tool::Pan => say("Pan · pinch to zoom"),
                Tool::Crop => say("Crop"),
            };
            (text, self.secondary())
        };

        let undo_enabled = undo_len > 0 && crop.is_none() && !discard_shown;
        let redo_enabled = redo_len > 0 && crop.is_none() && !discard_shown;
        let save_enabled = !saving && crop.is_none() && !discard_shown;
        let top_group = glass_group(&self.look)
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
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.icon_button(
                "editor-back",
                Glyph::Builtin(Icon::Back),
                cx,
                |this, _, cx| this.editor_back(cx),
            ))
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.ink())
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(subtitle_color)
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .child(self.editor_round_button(
                "editor-undo",
                Glyph::App(AppIcon::Undo),
                undo_enabled,
                false,
                cx,
                |this, cx| this.editor_undo(cx),
            ))
            .child(self.editor_round_button(
                "editor-redo",
                Glyph::App(AppIcon::Redo),
                redo_enabled,
                false,
                cx,
                |this, cx| this.editor_redo(cx),
            ))
            .child(self.editor_round_button(
                "editor-save",
                Glyph::App(AppIcon::Save),
                save_enabled,
                true,
                cx,
                |this, cx| this.editor_save(cx),
            ));

        let mut context_group = glass_group(&self.look)
            .id("editor-context")
            .absolute()
            .top(px(self.status_top + INSET + GROUP_HEIGHT + TOP_GAP))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(CONTEXT_H))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .on_click(|_, _, cx| cx.stop_propagation());
        if tool == Tool::Crop && crop.is_some() {
            context_group = context_group
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(self.secondary())
                        .child(say("Drag corners to crop")),
                )
                .child(self.pill(
                    "editor-crop-cancel",
                    "Cancel",
                    false,
                    cx,
                    |this, _, cx| this.editor_cancel_crop(cx),
                ))
                .child(self.pill(
                    "editor-crop-apply",
                    "Apply",
                    true,
                    cx,
                    |this, _, cx| this.editor_apply_crop(cx),
                ));
        } else if tool == Tool::Pan {
            context_group = context_group.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .child(say("Drag to pan · pinch or double-tap to zoom")),
            );
        } else {
            let mut colors = div()
                .id("editor-colors")
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .overflow_x_scroll()
                .overflow_y_hidden()
                .track_scroll(&colors_scroll);
            for (index, rgb) in PALETTE.iter().enumerate() {
                let selected = index == color_index;
                colors = colors.child(
                    div()
                        .id(format!("editor-color-{index}"))
                        .size(px(32.))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border(px(2.))
                        .border_color(if selected {
                            self.accent()
                        } else {
                            color(0xFFFFFF, 0.0)
                        })
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.editor_set_color(index, cx)),
                        )
                        .child(
                            div()
                                .size(px(22.))
                                .rounded_full()
                                .bg(solid(*rgb))
                                .border(px(1.))
                                .border_color(color(
                                    0xFFFFFF,
                                    if *rgb == 0xFFFFFF { 0.5 } else { 0.2 },
                                )),
                        ),
                );
            }
            colors = colors.child(
                div()
                    .w(px(1.))
                    .h(px(24.))
                    .flex_none()
                    .bg(color(self.look.palette.foreground, 0.16)),
            );
            for (index, lp) in STROKES.iter().enumerate() {
                let selected = index == stroke_index;
                let diameter = 6.0 + lp * 1.6;
                colors = colors.child(
                    div()
                        .id(format!("editor-width-{index}"))
                        .size(px(32.))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |cell| {
                            cell.bg(color(self.look.palette.foreground, 0.10))
                        })
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.editor_set_stroke(index, cx)),
                        )
                        .child(
                            div()
                                .size(px(diameter))
                                .rounded_full()
                                .bg(if selected { self.accent() } else { self.ink() }),
                        ),
                );
            }
            context_group = context_group.child(colors);
        }

        let mut tools_row = div()
            .id("editor-tools")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_x_scroll()
            .overflow_y_hidden()
            .track_scroll(&tools_scroll);
        let tool_list: [(Tool, AppIcon, &'static str); 6] = [
            (Tool::Marker, AppIcon::Marker, "marker"),
            (Tool::Pen, AppIcon::Pen, "pen"),
            (Tool::Rect, AppIcon::Rect, "rect"),
            (Tool::Ellipse, AppIcon::Ellipse, "ellipse"),
            (Tool::Arrow, AppIcon::Arrow, "arrow"),
            (Tool::Pan, AppIcon::Pan, "pan"),
        ];
        for (entry, icon, key) in tool_list {
            tools_row = tools_row.child(self.editor_round_button(
                format!("editor-tool-{key}"),
                Glyph::App(icon),
                true,
                tool == entry,
                cx,
                move |this, cx| this.editor_select_tool(entry, cx),
            ));
        }
        tools_row = tools_row.child(
            div()
                .w(px(1.))
                .h(px(24.))
                .flex_none()
                .bg(color(self.look.palette.foreground, 0.16)),
        );
        tools_row = tools_row.child(self.editor_round_button(
            "editor-tool-crop",
            Glyph::App(AppIcon::Crop),
            true,
            tool == Tool::Crop,
            cx,
            |this, cx| this.editor_select_tool(Tool::Crop, cx),
        ));
        let rotate_enabled = crop.is_none() && !discard_shown;
        tools_row = tools_row
            .child(self.editor_round_button(
                "editor-rotate-left",
                Glyph::App(AppIcon::RotateLeft),
                rotate_enabled,
                false,
                cx,
                |this, cx| this.editor_rotate(false, cx),
            ))
            .child(self.editor_round_button(
                "editor-rotate-right",
                Glyph::App(AppIcon::RotateRight),
                rotate_enabled,
                false,
                cx,
                |this, cx| this.editor_rotate(true, cx),
            ));
        let tools_group = glass_group(&self.look)
            .id("editor-tools-bar")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(px(GESTURE_INSET + INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(tools_row);

        let mut layer = div()
            .id("editor")
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(0x000000, 0.94))
            .font(self.font.clone())
            .text_color(self.ink())
            .child(stage)
            .child(top_group)
            .child(context_group)
            .child(tools_group);

        let pinch_entity = entity.clone();
        layer = layer.on_pinch(move |event, _, cx| {
            let delta = event.delta;
            let position = event.position;
            let phase = event.phase;
            pinch_entity.update(cx, |this, cx| {
                this.editor_pinch(delta, position, phase, cx)
            });
        });

        if discard_shown {
            let dim = motion::DIM_ALPHA * discard_appear;
            let travel = motion::BOTTOM_TRAVEL * (1.0 - discard_appear);
            let body = modal_sheet(&self.look)
                .id("editor-discard-sheet")
                .px(px(PAD))
                .pt(px(18.))
                .pb(px(GESTURE_INSET + INSET))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(ISLAND_GAP))
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(say("Discard changes?")),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(self.secondary())
                                .child(say("Your edits haven't been saved.")),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(self.pill(
                                    "editor-keep",
                                    "Keep editing",
                                    false,
                                    cx,
                                    |this, _, cx| this.editor_close_discard(cx),
                                ))
                                .child(self.editor_destructive_pill(
                                    "editor-discard",
                                    "Discard",
                                    cx,
                                )),
                        ),
                );
            let modal = modal_layer(dim)
                .id("editor-discard-layer")
                .flex()
                .flex_col()
                .justify_end()
                .on_click(cx.listener(|this, _, _, cx| this.editor_close_discard(cx)))
                .child(
                    div()
                        .relative()
                        .top(px(travel))
                        .opacity(discard_appear)
                        .child(body),
                );
            layer = layer.child(
                div()
                    .id("editor-discard")
                    .absolute()
                    .inset_0()
                    .child(modal),
            );
        }

        Some(layer)
    }
}
