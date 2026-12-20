//! Editor layout: each logical line shaped with the syntax runs that colour
//! it, wrapped to the viewport width, plus the geometry used for painting the
//! selection and cursor and for mapping taps back to byte offsets.

use std::ops::Range;

use denial_look::{Appearance, Look};
use denial_look_gpui::{color, solid};
use gpui::{
    Bounds, Font, Hsla, Pixels, Point, ShapedLine, SharedString, TextRun, UnderlineStyle, Window,
    WrappedLine, point, px, size,
};

use crate::document::Document;
use crate::syntax::{self, TokenSpan};

/// The font size and line height an editor pass is drawn with.
#[derive(Clone)]
pub(crate) struct Metrics {
    pub(crate) font_size: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) font: Font,
    pub(crate) color: Hsla,
}

impl Metrics {
    pub(crate) fn of(window: &Window) -> Self {
        let style = window.text_style();
        Self {
            font_size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            font: style.font(),
            color: style.color,
        }
    }
}

pub(crate) struct LineLayout {
    /// Byte range of the line's text in the document, excluding its newline.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) has_newline: bool,
    /// Top of the line in the editor's text area, gutter included.
    pub(crate) y: Pixels,
    /// Wrapped visual rows the line occupies.
    pub(crate) rows: usize,
    /// Height of all the wrapped rows.
    pub(crate) height: Pixels,
    /// None for an empty line, which shapes nothing.
    pub(crate) shaped: Option<WrappedLine>,
}

pub(crate) struct EditorLayout {
    pub(crate) lines: Vec<LineLayout>,
    pub(crate) numbers: Vec<ShapedLine>,
    pub(crate) line_height: Pixels,
    pub(crate) gutter: Pixels,
    pub(crate) number_width: Pixels,
    pub(crate) content_right: Pixels,
    pub(crate) height: Pixels,
    pub(crate) text_len: usize,
}

impl EditorLayout {
    pub(crate) fn build(
        doc: &Document,
        look: &Look,
        metrics: &Metrics,
        width: Pixels,
        marked: Option<Range<usize>>,
        window: &Window,
    ) -> Self {
        let text = &doc.text;
        let text_len = text.len();
        let mut starts = vec![0usize];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(index + 1);
            }
        }
        let line_count = starts.len();
        let font_size = f32::from(metrics.font_size);
        let digits = line_count.to_string().len() as f32;
        let digit_width = font_size * 0.62;
        let left_pad = 10.0;
        let right_pad = 10.0;
        let gutter_w = left_pad + digits * digit_width + right_pad;
        let gutter = px(gutter_w);
        let edge_pad = px(12.0);
        let content_right = (width - edge_pad).max(gutter + px(32.0));
        let wrap_width = (content_right - gutter).max(px(32.0));
        let number_width = (gutter - px(6.0)).max(px(8.0));
        let number_size = px((font_size - 1.0).max(9.0));
        let number_color = solid(look.palette.secondary);

        let tokens = syntax::tokenize(doc.language, text);
        let mut lines = Vec::with_capacity(line_count);
        let mut numbers = Vec::with_capacity(line_count);
        let mut y = px(0.);
        let mut token_cursor = 0usize;

        for line_index in 0..line_count {
            let start = starts[line_index];
            let has_newline = line_index + 1 < line_count;
            let end = if has_newline {
                starts[line_index + 1] - 1
            } else {
                text_len
            };
            let line_text = &text[start..end];
            let shaped = if line_text.is_empty() {
                None
            } else {
                let runs = line_runs(
                    start,
                    end,
                    &tokens,
                    &mut token_cursor,
                    look.appearance,
                    metrics,
                    marked.as_ref(),
                );
                window
                    .text_system()
                    .shape_text(
                        SharedString::from(line_text.to_owned()),
                        metrics.font_size,
                        &runs,
                        Some(wrap_width),
                        None,
                    )
                    .ok()
                    .and_then(|lines| lines.into_iter().next())
            };
            let rows = shaped
                .as_ref()
                .map_or(1, |line| line.wrap_boundaries().len() + 1);
            let height = metrics.line_height * rows as f32;
            lines.push(LineLayout {
                start,
                end,
                has_newline,
                y,
                rows,
                height,
                shaped,
            });

            let number_text: SharedString = (line_index + 1).to_string().into();
            let number_run = TextRun {
                len: number_text.len(),
                font: metrics.font.clone(),
                color: number_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            numbers.push(window.text_system().shape_line(
                number_text,
                number_size,
                &[number_run],
                None,
            ));
            y += height;
        }

        Self {
            lines,
            numbers,
            line_height: metrics.line_height,
            gutter,
            number_width,
            content_right,
            height: y.max(metrics.line_height),
            text_len,
        }
    }

    /// The logical line containing `offset`.
    pub(crate) fn line_of_offset(&self, offset: usize) -> usize {
        let offset = offset.min(self.text_len);
        match self.lines.binary_search_by_key(&offset, |line| line.start) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        }
    }

    /// Where the byte `offset` sits in the editor, gutter included.
    pub(crate) fn position_for_offset(&self, offset: usize) -> Point<Pixels> {
        let offset = offset.min(self.text_len);
        let line = &self.lines[self.line_of_offset(offset)];
        let column = offset.clamp(line.start, line.end) - line.start;
        match &line.shaped {
            Some(shaped) => {
                let at = shaped
                    .position_for_index(column, self.line_height)
                    .unwrap_or_default();
                point(self.gutter + at.x, line.y + at.y)
            }
            None => point(self.gutter, line.y),
        }
    }

    /// The byte offset closest to a point in the editor's coordinates.
    pub(crate) fn index_for_point(&self, local: Point<Pixels>) -> usize {
        if local.y < px(0.) {
            return 0;
        }
        if local.y >= self.height {
            return self.text_len;
        }
        let index = match self.lines.binary_search_by(|line| {
            line.y
                .partial_cmp(&local.y)
                .unwrap_or(std::cmp::Ordering::Equal)
        }) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line = &self.lines[index];
        let x = (local.x - self.gutter).max(px(0.));
        let y = (local.y - line.y).clamp(px(0.), (line.height - px(1.)).max(px(0.)));
        match &line.shaped {
            Some(shaped) => {
                let (Ok(column) | Err(column)) =
                    shaped.closest_index_for_position(point(x, y), self.line_height);
                line.start + column.min(line.end - line.start)
            }
            None => line.start,
        }
    }

    /// The full width and height of the logical line at `offset`, for the
    /// current-line tint.
    pub(crate) fn line_bounds(&self, offset: usize) -> Bounds<Pixels> {
        let line = &self.lines[self.line_of_offset(offset)];
        Bounds::new(
            point(self.gutter, line.y),
            size((self.content_right - self.gutter).max(px(0.)), line.height),
        )
    }

    /// One rectangle per visual row covered by `range`, in editor
    /// coordinates. A selection that includes a newline reaches the end of
    /// its row.
    pub(crate) fn selection_bounds(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        if range.start >= range.end || self.lines.is_empty() {
            return Vec::new();
        }
        let first = self.line_of_offset(range.start);
        let last = self.line_of_offset(range.end.saturating_sub(1).max(range.start));
        let mut out = Vec::new();
        for line_index in first..=last.min(self.lines.len() - 1) {
            let line = &self.lines[line_index];
            let line_span_end = line.end + usize::from(line.has_newline);
            if line_span_end <= range.start || line.start >= range.end {
                continue;
            }
            let content_len = line.end - line.start;
            let a = range.start.saturating_sub(line.start).min(content_len);
            let raw_b = range.end.saturating_sub(line.start);
            let b = raw_b.min(content_len);
            let includes_newline = line.has_newline && raw_b > content_len;
            let line_pos = |column: usize| match &line.shaped {
                Some(shaped) => shaped
                    .position_for_index(column, self.line_height)
                    .unwrap_or_default(),
                None => point(px(0.), px(0.)),
            };
            let start_at = line_pos(a);
            let end_at = if includes_newline {
                point(
                    px(0.),
                    self.line_height * line.rows.saturating_sub(1) as f32,
                )
            } else {
                line_pos(b)
            };
            let x0 = self.gutter + start_at.x;
            let y0 = line.y + start_at.y;
            let x1 = if includes_newline {
                self.content_right
            } else {
                self.gutter + end_at.x
            };
            let y1 = if includes_newline {
                line.y + end_at.y
            } else {
                (line.y + end_at.y).max(y0)
            };
            let row = |x_from: Pixels, x_to: Pixels, top: Pixels| {
                let width = (x_to - x_from).max(px(0.));
                Bounds::new(point(x_from, top), size(width, self.line_height))
            };
            if y0 == y1 {
                if x1 > x0 {
                    out.push(row(
                        x0.min(self.content_right),
                        x1.min(self.content_right),
                        y0,
                    ));
                }
            } else {
                if x0 < self.content_right {
                    out.push(row(x0, self.content_right, y0));
                }
                let mut top = y0 + self.line_height;
                while top < y1 {
                    out.push(row(self.gutter, self.content_right, top));
                    top += self.line_height;
                }
                if x1 > self.gutter {
                    out.push(row(self.gutter, x1.min(self.content_right), y1));
                }
            }
        }
        out
    }
}

fn line_runs(
    start: usize,
    end: usize,
    tokens: &[TokenSpan],
    token_cursor: &mut usize,
    appearance: Appearance,
    metrics: &Metrics,
    marked: Option<&Range<usize>>,
) -> Vec<TextRun> {
    let mut segments: Vec<(usize, usize, Hsla)> = Vec::new();
    while *token_cursor < tokens.len() && tokens[*token_cursor].end <= start {
        *token_cursor += 1;
    }
    let mut cursor = start;
    let mut index = *token_cursor;
    while index < tokens.len() && tokens[index].start < end {
        let span = &tokens[index];
        let from = span.start.max(start);
        let to = span.end.min(end);
        if from > cursor {
            segments.push((cursor, from, metrics.color));
        }
        if to > from {
            let token_from = from.max(cursor);
            if to > token_from {
                segments.push((
                    token_from,
                    to,
                    color(syntax::color_rgb(span.kind, appearance), 1.0),
                ));
                cursor = cursor.max(to);
            }
        }
        if span.end > end {
            break;
        }
        index += 1;
    }
    *token_cursor = index;
    if cursor < end {
        segments.push((cursor, end, metrics.color));
    }

    let mut runs = Vec::new();
    for (from, to, text_color) in segments {
        if from >= to {
            continue;
        }
        let underline_for = |text_color: Hsla| UnderlineStyle {
            color: Some(text_color),
            thickness: px(1.),
            wavy: false,
        };
        match marked {
            Some(mark) if mark.start < to && mark.end > from => {
                let mark_from = from.max(mark.start);
                let mark_to = to.min(mark.end);
                if from < mark_from {
                    push_run(&mut runs, from..mark_from, text_color, None, metrics);
                }
                if mark_from < mark_to {
                    push_run(
                        &mut runs,
                        mark_from..mark_to,
                        text_color,
                        Some(underline_for(text_color)),
                        metrics,
                    );
                }
                if mark_to < to {
                    push_run(&mut runs, mark_to..to, text_color, None, metrics);
                }
            }
            _ => push_run(&mut runs, from..to, text_color, None, metrics),
        }
    }
    runs
}

fn push_run(
    runs: &mut Vec<TextRun>,
    range: Range<usize>,
    text_color: Hsla,
    underline: Option<UnderlineStyle>,
    metrics: &Metrics,
) {
    let len = range.end.saturating_sub(range.start);
    if len == 0 {
        return;
    }
    runs.push(TextRun {
        len,
        font: metrics.font.clone(),
        color: text_color,
        background_color: None,
        underline,
        strikethrough: None,
    });
}
