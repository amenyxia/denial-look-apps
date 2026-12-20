//! The app's assets: Denial's icon set plus the glyphs Gallery draws that it
//! does not carry.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Pixels, Result, SharedString, Svg, prelude::*, svg};

/// Glyphs Denial's own set lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    ChevronLeft,
    HeartFilled,
    External,
    Edit,
    Undo,
    Redo,
    Marker,
    Pen,
    Rect,
    Ellipse,
    Arrow,
    Pan,
    Crop,
    RotateLeft,
    RotateRight,
    Save,
}

const ALL: [AppIcon; 16] = [
    AppIcon::ChevronLeft,
    AppIcon::HeartFilled,
    AppIcon::External,
    AppIcon::Edit,
    AppIcon::Undo,
    AppIcon::Redo,
    AppIcon::Marker,
    AppIcon::Pen,
    AppIcon::Rect,
    AppIcon::Ellipse,
    AppIcon::Arrow,
    AppIcon::Pan,
    AppIcon::Crop,
    AppIcon::RotateLeft,
    AppIcon::RotateRight,
    AppIcon::Save,
];

impl AppIcon {
    fn name(self) -> &'static str {
        match self {
            AppIcon::ChevronLeft => "chevron-left",
            AppIcon::HeartFilled => "heart-filled",
            AppIcon::External => "external",
            AppIcon::Edit => "edit",
            AppIcon::Undo => "undo",
            AppIcon::Redo => "redo",
            AppIcon::Marker => "marker",
            AppIcon::Pen => "pen",
            AppIcon::Rect => "rect",
            AppIcon::Ellipse => "ellipse",
            AppIcon::Arrow => "arrow",
            AppIcon::Pan => "pan",
            AppIcon::Crop => "crop",
            AppIcon::RotateLeft => "rotate-left",
            AppIcon::RotateRight => "rotate-right",
            AppIcon::Save => "save",
        }
    }

    fn shapes(self) -> &'static str {
        match self {
            AppIcon::ChevronLeft => r#"<path d="M15 5l-7 7 7 7"/>"#,
            AppIcon::HeartFilled => {
                r#"<path fill="black" stroke="none" d="M12 20.2S3.8 15.2 3.8 9.5A4.7 4.7 0 0112 6.4a4.7 4.7 0 018.2 3.1c0 5.7-8.2 10.7-8.2 10.7z"/>"#
            }
            AppIcon::External => {
                r#"<path d="M13.5 4.5H19.5V10.5M19.5 4.5L11.5 12.5M17.5 14v4.5a1.5 1.5 0 01-1.5 1.5H5.5A1.5 1.5 0 014 18.5V8a1.5 1.5 0 011.5-1.5H10"/>"#
            }
            AppIcon::Edit => {
                r#"<path d="M4 20h16"/><path d="M5.5 16.5l9.8-9.8 3 3-9.8 9.8H5.5z"/><path d="M13.8 8.2l3 3"/>"#
            }
            AppIcon::Undo => {
                r#"<path d="M8 6h6a5 5 0 010 10H8"/><path d="M11.5 2.5L8 6l3.5 3.5"/>"#
            }
            AppIcon::Redo => {
                r#"<path d="M16 6h-6a5 5 0 000 10h6"/><path d="M12.5 2.5L16 6l-3.5 3.5"/>"#
            }
            AppIcon::Marker => {
                r#"<path d="M14 4l6 6-8 8-6-6z"/><path d="M10 20l-5 1 1-5"/><path d="M11 7l6 6"/>"#
            }
            AppIcon::Pen => {
                r#"<path d="M4 20l4.2-1L18.5 8.7a2.5 2.5 0 00-3.5-3.5L4.7 15.5z"/><path d="M13.5 7.5l3.5 3.5"/>"#
            }
            AppIcon::Rect => r#"<rect x="4" y="6.5" width="16" height="11" rx="2"/>"#,
            AppIcon::Ellipse => r#"<ellipse cx="12" cy="12" rx="8" ry="6.5"/>"#,
            AppIcon::Arrow => r#"<path d="M5 19L18.5 5.5"/><path d="M11 5h8v8"/>"#,
            AppIcon::Pan => {
                r#"<path d="M12 3v18M3 12h18"/><path d="M12 3l-3 3M12 3l3 3M12 21l-3-3M12 21l3-3M3 12l3-3M3 12l3 3M21 12l-3-3M21 12l-3 3"/>"#
            }
            AppIcon::Crop => r#"<path d="M7 3v14h14M3 7h14v14"/>"#,
            AppIcon::RotateLeft => {
                r#"<path d="M4 8h8a5.5 5.5 0 010 11H7"/><path d="M8 4L4 8l4 4"/>"#
            }
            AppIcon::RotateRight => {
                r#"<path d="M20 8h-8a5.5 5.5 0 000 11h5"/><path d="M16 4l4 4-4 4"/>"#
            }
            AppIcon::Save => r#"<path d="M12 4v10"/><path d="M8 10l4 4 4-4"/><path d="M5 19h14"/>"#,
        }
    }

    fn path(self) -> String {
        format!("icons/{}.svg", self.name())
    }
}

/// `icon`, `size` lp square, in `color`.
pub fn icon(icon: AppIcon, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

fn document(icon: AppIcon) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon.shapes()
    )
}

/// Denial's icons, and this app's on top.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(icon) = ALL.iter().find(|icon| icon.path() == path) {
            return Ok(Some(Cow::Owned(document(*icon).into_bytes())));
        }
        denial_look_gpui::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = denial_look_gpui::Assets.list(path)?;
        paths.extend(
            ALL.iter()
                .map(|icon| SharedString::from(icon.path()))
                .filter(|icon| icon.starts_with(path)),
        );
        Ok(paths)
    }
}
