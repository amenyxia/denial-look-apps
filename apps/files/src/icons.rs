//! The app's assets: Denial's icon set plus the few file-manager glyphs it
//! does not have. Served to GPUI through `with_assets`.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Pixels, Result, SharedString, Svg, prelude::*, svg};

/// Glyphs Denial's own set lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    Folder,
    File,
    Video,
    Document,
    Home,
    Download,
    List,
}

const ALL: [AppIcon; 7] = [
    AppIcon::Folder,
    AppIcon::File,
    AppIcon::Video,
    AppIcon::Document,
    AppIcon::Home,
    AppIcon::Download,
    AppIcon::List,
];

impl AppIcon {
    fn name(self) -> &'static str {
        match self {
            AppIcon::Folder => "folder",
            AppIcon::File => "file",
            AppIcon::Video => "video",
            AppIcon::Document => "document",
            AppIcon::Home => "home",
            AppIcon::Download => "download",
            AppIcon::List => "list",
        }
    }

    fn shapes(self) -> &'static str {
        match self {
            AppIcon::Folder => {
                r#"<path d="M3 7.5A2.5 2.5 0 015.5 5h3.7l2 2h7.3A2.5 2.5 0 0121 9.5v7A2.5 2.5 0 0118.5 19h-13A2.5 2.5 0 013 16.5z"/>"#
            }
            AppIcon::File => r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>"#,
            AppIcon::Video => {
                r#"<rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M10 9.2l5 2.8-5 2.8z"/>"#
            }
            AppIcon::Document => {
                r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>"#
            }
            AppIcon::Home => {
                r#"<path d="M4 11l8-7 8 7"/><path d="M6 10v10h12V10"/><path d="M10 20v-5h4v5"/>"#
            }
            AppIcon::Download => r#"<path d="M12 3v12M7 10l5 5 5-5M5 20h14"/>"#,
            AppIcon::List => {
                r#"<path d="M8 6h12M8 12h12M8 18h12"/><circle cx="4" cy="6" r="1"/><circle cx="4" cy="12" r="1"/><circle cx="4" cy="18" r="1"/>"#
            }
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
