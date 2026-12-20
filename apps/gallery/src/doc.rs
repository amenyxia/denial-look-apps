//! The editor's document: the picture, the shapes drawn over it, and the
//! rasteriser that flattens them for cropping, rotating and saving.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, RgbaImage};

/// Highlighter ink is translucent so the picture shows through.
pub const HIGHLIGHT_ALPHA: f32 = 0.38;

/// The tools on the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Marker,
    Pen,
    Rect,
    Ellipse,
    Arrow,
    Pan,
    Crop,
}

impl Tool {
    /// Whether this tool draws a shape.
    pub fn draws(self) -> bool {
        !matches!(self, Tool::Pan | Tool::Crop)
    }
}

/// One mark, in the picture's own pixel coordinates so it stays put under
/// zoom, rotation and cropping.
#[derive(Clone, Debug)]
pub enum Shape {
    /// A freehand stroke or highlighter run. Points are connected in order;
    /// `width` is the full stroke width in picture pixels.
    Stroke {
        points: Vec<(f32, f32)>,
        color: [u8; 4],
        width: f32,
    },
    Rect {
        from: (f32, f32),
        to: (f32, f32),
        color: [u8; 4],
        width: f32,
    },
    Ellipse {
        from: (f32, f32),
        to: (f32, f32),
        color: [u8; 4],
        width: f32,
    },
    Arrow {
        from: (f32, f32),
        to: (f32, f32),
        color: [u8; 4],
        width: f32,
    },
}

impl Shape {
    /// The colour and width every part of the shape is drawn with.
    pub fn color(&self) -> [u8; 4] {
        match self {
            Shape::Stroke { color, .. }
            | Shape::Rect { color, .. }
            | Shape::Ellipse { color, .. }
            | Shape::Arrow { color, .. } => *color,
        }
    }

    pub fn width(&self) -> f32 {
        match self {
            Shape::Stroke { width, .. }
            | Shape::Rect { width, .. }
            | Shape::Ellipse { width, .. }
            | Shape::Arrow { width, .. } => *width,
        }
    }
}

/// A picture being edited: the flattened base (shared between undo steps
/// until a crop or rotation makes a new one) and the marks on top.
#[derive(Clone)]
pub struct Doc {
    pub base: Arc<RgbaImage>,
    pub shapes: Vec<Shape>,
}

impl Doc {
    pub fn load(path: &Path) -> Result<Doc, String> {
        let mut decoder = image::ImageReader::open(path)
            .map_err(|error| format!("Couldn't open picture: {error}"))?
            .with_guessed_format()
            .map_err(|error| format!("Couldn't read picture: {error}"))?
            .into_decoder()
            .map_err(|error| format!("Couldn't decode picture: {error}"))?;
        let orientation = decoder
            .orientation()
            .map_err(|error| format!("Couldn't read picture orientation: {error}"))?;
        let mut decoded = DynamicImage::from_decoder(decoder)
            .map_err(|error| format!("Couldn't decode picture: {error}"))?;
        decoded.apply_orientation(orientation);
        let picture = decoded.to_rgba8();
        Ok(Doc {
            base: Arc::new(picture),
            shapes: Vec::new(),
        })
    }

    /// The picture as it looks with every mark drawn onto it.
    pub fn flatten(&self) -> RgbaImage {
        flatten(&self.base, &self.shapes)
    }

    /// Flattens the marks, cuts out `(x, y, w, h)` in picture pixels and
    /// makes the result the new base.
    pub fn crop(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let mut flat = self.flatten();
        let (iw, ih) = flat.dimensions();
        if iw == 0 || ih == 0 {
            return;
        }
        let x0 = x.round().clamp(0.0, (iw - 1) as f32) as u32;
        let y0 = y.round().clamp(0.0, (ih - 1) as f32) as u32;
        let x1 = (x + w).round().clamp((x0 + 1) as f32, iw as f32) as u32;
        let y1 = (y + h).round().clamp((y0 + 1) as f32, ih as f32) as u32;
        let cropped = image::imageops::crop(&mut flat, x0, y0, x1 - x0, y1 - y0).to_image();
        self.base = Arc::new(cropped);
        self.shapes.clear();
    }

    /// Flattens the marks and turns the picture a quarter turn.
    pub fn rotate(&mut self, clockwise: bool) {
        let flat = self.flatten();
        let turned = if clockwise {
            image::imageops::rotate90(&flat)
        } else {
            image::imageops::rotate270(&flat)
        };
        self.base = Arc::new(turned);
        self.shapes.clear();
    }
}

/// Draws every shape onto a copy of `base`.
pub fn flatten(base: &RgbaImage, shapes: &[Shape]) -> RgbaImage {
    let mut out = base.clone();
    for shape in shapes {
        draw_shape(&mut out, shape);
    }
    out
}

/// Where a saved copy of `source` goes: beside it, `<stem>-edited.<ext>`,
/// with `-2`, `-3`… when that name is taken. JPEGs stay JPEG; everything
/// else is written as PNG.
pub fn export_path(source: &Path) -> PathBuf {
    let parent = source
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("picture");
    let ext = if is_jpeg(source) {
        source
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .filter(|ext| ext == "jpg" || ext == "jpeg")
            .unwrap_or_else(|| "jpg".to_owned())
    } else {
        "png".to_owned()
    };
    let mut n = 1u32;
    loop {
        let suffix = if n == 1 {
            "-edited".to_owned()
        } else {
            format!("-edited-{n}")
        };
        let candidate = parent.join(format!("{stem}{suffix}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

fn is_jpeg(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg")
    )
}

/// Writes `picture` to `path`: JPEG at quality 92 for `.jpg`/`.jpeg`,
/// otherwise PNG.
pub fn save_image(picture: &RgbaImage, path: &Path) -> Result<(), String> {
    let (width, height) = picture.dimensions();
    let result = if is_jpeg(path) {
        let mut rgb = image::RgbImage::new(width, height);
        for (dst, src) in rgb.pixels_mut().zip(picture.pixels()) {
            dst.0 = [src.0[0], src.0[1], src.0[2]];
        }
        let file = File::create(path).map_err(|error| format!("Couldn't create file: {error}"))?;
        let mut encoder = JpegEncoder::new_with_quality(file, 92);
        encoder
            .encode_image(&rgb)
            .map_err(|error| format!("Couldn't encode JPEG: {error}"))
    } else {
        let file = File::create(path).map_err(|error| format!("Couldn't create file: {error}"))?;
        let encoder = PngEncoder::new(file);
        encoder
            .write_image(picture.as_raw(), width, height, ExtendedColorType::Rgba8)
            .map_err(|error| format!("Couldn't encode PNG: {error}"))
    };
    result
}

// ------------------------------------------------------------- rasteriser

fn draw_shape(image: &mut RgbaImage, shape: &Shape) {
    match shape {
        Shape::Stroke {
            points,
            color,
            width,
        } => draw_polyline(image, points, *color, *width, false),
        Shape::Rect {
            from,
            to,
            color,
            width,
        } => draw_rect(image, *from, *to, *color, *width),
        Shape::Ellipse {
            from,
            to,
            color,
            width,
        } => {
            let points = ellipse_points(*from, *to);
            draw_polyline(image, &points, *color, *width, true);
        }
        Shape::Arrow {
            from,
            to,
            color,
            width,
        } => {
            let segments = arrow_polylines(*from, *to, *width);
            for points in segments {
                draw_polyline(image, &points, *color, *width, false);
            }
        }
    }
}

/// Points around an ellipse inscribed in the rectangle spanned by `from`
/// and `to`. Enough points that the outline is smooth at phone zoom.
pub fn ellipse_points(from: (f32, f32), to: (f32, f32)) -> Vec<(f32, f32)> {
    let cx = (from.0 + to.0) * 0.5;
    let cy = (from.1 + to.1) * 0.5;
    let rx = (to.0 - from.0).abs() * 0.5;
    let ry = (to.1 - from.1).abs() * 0.5;
    let count = ((rx.max(ry) as f32).sqrt() * 8.0).clamp(64.0, 320.0) as usize;
    (0..count)
        .map(|index| {
            let angle = index as f32 / count as f32 * std::f32::consts::TAU;
            (cx + rx * angle.cos(), cy + ry * angle.sin())
        })
        .collect()
}

/// The three polylines of an arrow: the shaft and the two barbs of the
/// head.
pub fn arrow_polylines(from: (f32, f32), to: (f32, f32), width: f32) -> [Vec<(f32, f32)>; 3] {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1e-3 {
        return [vec![from, to], vec![to, to], vec![to, to]];
    }
    let ux = dx / length;
    let uy = dy / length;
    // The head grows with the stroke and the arrow, but can never be
    // longer than the arrow itself: a short drag has to stay an arrow.
    let max_head = (length * 0.45).max(0.0);
    let min_head = (width * 3.0).min(max_head);
    let head = (width * 4.0 + length * 0.16).clamp(min_head, max_head);
    let angle = 0.5f32;
    let (sin, cos) = angle.sin_cos();
    let wing = |sign: f32| {
        let bx = -ux * cos + (-uy) * sign * sin;
        let by = -uy * cos + ux * sign * sin;
        (to.0 + bx * head, to.1 + by * head)
    };
    [
        vec![from, to],
        vec![to, wing(1.0)],
        vec![to, wing(-1.0)],
    ]
}

fn draw_rect(image: &mut RgbaImage, from: (f32, f32), to: (f32, f32), color: [u8; 4], width: f32) {
    let (iw, ih) = image.dimensions();
    let cx = (from.0 + to.0) * 0.5;
    let cy = (from.1 + to.1) * 0.5;
    let hx = (to.0 - from.0).abs() * 0.5;
    let hy = (to.1 - from.1).abs() * 0.5;
    let half = width * 0.5;
    let reach = half + 1.0;
    let x0 = ((cx - hx - reach).floor().max(0.0)) as i64;
    let y0 = ((cy - hy - reach).floor().max(0.0)) as i64;
    let x1 = ((cx + hx + reach).ceil().min(iw as f32)) as i64;
    let y1 = ((cy + hy + reach).ceil().min(ih as f32)) as i64;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        let py = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let px = x as f32 + 0.5 - cx;
            let qx = px.abs() - hx;
            let qy = py.abs() - hy;
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            let distance = (outside + inside).abs();
            let coverage = (half + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend(image, x as u32, y as u32, color, coverage);
            }
        }
    }
}

/// Draws a connected run of round-capped segments. A single point makes a
/// dot. Coverage is gathered over the stroke's bounding box first so a
/// translucent highlighter does not darken where its own segments overlap.
fn draw_polyline(
    image: &mut RgbaImage,
    points: &[(f32, f32)],
    color: [u8; 4],
    width: f32,
    closed: bool,
) {
    let (iw, ih) = image.dimensions();
    if points.is_empty() || iw == 0 || ih == 0 {
        return;
    }
    let radius = (width * 0.5).max(0.35);
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let x0 = ((min_x - radius - 1.0).floor().max(0.0)) as i64;
    let y0 = ((min_y - radius - 1.0).floor().max(0.0)) as i64;
    let x1 = ((max_x + radius + 1.0).ceil().min(iw as f32)) as i64;
    let y1 = ((max_y + radius + 1.0).ceil().min(ih as f32)) as i64;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let bw = (x1 - x0) as usize;
    let bh = (y1 - y0) as usize;
    let mut coverage = vec![0.0f32; bw * bh];

    if points.len() == 1 {
        stamp_segment(
            &mut coverage,
            bw,
            x0,
            y0,
            x1,
            y1,
            points[0],
            points[0],
            radius,
        );
    } else {
        for pair in points.windows(2) {
            stamp_segment(
                &mut coverage,
                bw,
                x0,
                y0,
                x1,
                y1,
                pair[0],
                pair[1],
                radius,
            );
        }
        if closed && points.len() > 2 {
            stamp_segment(
                &mut coverage,
                bw,
                x0,
                y0,
                x1,
                y1,
                points[points.len() - 1],
                points[0],
                radius,
            );
        }
    }

    for y in y0..y1 {
        for x in x0..x1 {
            let c = coverage[(y - y0) as usize * bw + (x - x0) as usize];
            if c > 0.0 {
                blend(image, x as u32, y as u32, color, c);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stamp_segment(
    coverage: &mut [f32],
    bw: usize,
    clip_x0: i64,
    clip_y0: i64,
    clip_x1: i64,
    clip_y1: i64,
    a: (f32, f32),
    b: (f32, f32),
    radius: f32,
) {
    let sx0 = ((a.0.min(b.0) - radius - 1.0).floor() as i64).max(clip_x0);
    let sy0 = ((a.1.min(b.1) - radius - 1.0).floor() as i64).max(clip_y0);
    let sx1 = ((a.0.max(b.0) + radius + 1.0).ceil() as i64).min(clip_x1);
    let sy1 = ((a.1.max(b.1) + radius + 1.0).ceil() as i64).min(clip_y1);
    if sx1 <= sx0 || sy1 <= sy0 {
        return;
    }
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let length_sq = vx * vx + vy * vy;
    for y in sy0..sy1 {
        let py = y as f32 + 0.5;
        for x in sx0..sx1 {
            let px = x as f32 + 0.5;
            let wx = px - a.0;
            let wy = py - a.1;
            let t = if length_sq > 1e-6 {
                ((wx * vx + wy * vy) / length_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dx = wx - vx * t;
            let dy = wy - vy * t;
            let distance = (dx * dx + dy * dy).sqrt();
            let c = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if c > 0.0 {
                let slot = &mut coverage[(y - clip_y0) as usize * bw + (x - clip_x0) as usize];
                if c > *slot {
                    *slot = c;
                }
            }
        }
    }
}

/// Source-over blend of one pixel, with straight RGBA colours.
fn blend(image: &mut RgbaImage, x: u32, y: u32, color: [u8; 4], coverage: f32) {
    let source_a = (color[3] as f32 / 255.0) * coverage.clamp(0.0, 1.0);
    if source_a <= 0.0 {
        return;
    }
    let dst = image.get_pixel_mut(x, y);
    let dst_a = dst.0[3] as f32 / 255.0;
    let out_a = source_a + dst_a * (1.0 - source_a);
    if out_a <= 0.0 {
        return;
    }
    for channel in 0..3 {
        let src = color[channel] as f32;
        let back = dst.0[channel] as f32;
        let out = (src * source_a + back * dst_a * (1.0 - source_a)) / out_a;
        dst.0[channel] = out.round().clamp(0.0, 255.0) as u8;
    }
    dst.0[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}
