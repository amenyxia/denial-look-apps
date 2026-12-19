//! Files settings in `$XDG_CONFIG_HOME/files/config.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Size => "Size",
            SortKey::Modified => "Modified",
            SortKey::Kind => "Kind",
        }
    }
}

/// A network address the user can come back to. The password is only kept
/// when they ask for it to be.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedMount {
    pub label: String,
    pub uri: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_hidden: bool,
    pub thumbnails: bool,
    pub view: ViewMode,
    pub sort: SortKey,
    pub ascending: bool,
    /// Interface size: 1.0 is the phone's normal size.
    #[serde(default = "default_scale")]
    pub scale: f32,
    pub saved_mounts: Vec<SavedMount>,
    /// Where the window was, to come back to it.
    pub last_location: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_hidden: false,
            thumbnails: true,
            view: ViewMode::List,
            sort: SortKey::Name,
            ascending: true,
            scale: default_scale(),
            saved_mounts: Vec::new(),
            last_location: None,
        }
    }
}

fn default_scale() -> f32 {
    1.0
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("files").join("config.json"))
}

impl Settings {
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(&path, text);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}
