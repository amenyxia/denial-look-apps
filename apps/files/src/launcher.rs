//! Picking an app for a file: reads the installed desktop entries, asks
//! GIO for the real content type and the default handler, and launches
//! through `gio launch` without waiting for the app.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::vfs::{self, Entry};

/// One installed application that can be handed a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// The desktop file's id, such as `org.gnome.TextEditor.desktop`.
    pub id: String,
    pub name: String,
    pub path: PathBuf,
}

/// What can open a file: its content type, the default app if there is one,
/// the apps registered for that kind, and every other GUI app to fall back
/// on when nothing knows the kind.
#[derive(Clone, Debug)]
pub struct Handlers {
    pub mime: String,
    pub default: Option<AppEntry>,
    pub apps: Vec<AppEntry>,
    pub others: Vec<AppEntry>,
}

/// What a tap on a file did.
pub enum OpenResult {
    /// The default app was started.
    Opened,
    /// No default (or the default failed): ask which app to use.
    Choose { entry: Entry, handlers: Handlers },
}

#[derive(Clone, Debug)]
struct Desktop {
    id: String,
    path: PathBuf,
    name: String,
    mime_types: Vec<String>,
    /// Hidden from the app grid, but still allowed as the system default
    /// for a kind of file (an installer, a terminal helper, and so on).
    no_display: bool,
}

/// Opens `entry` with its default app; falls back to a chooser when the
/// kind has no handler or the default would not start.
pub fn open(entry: &Entry) -> Result<OpenResult, String> {
    let handlers = resolve(entry);
    let mut launch_error = None;
    if let Some(default) = &handlers.default {
        match launch(&default.path, &entry.uri) {
            Ok(()) => return Ok(OpenResult::Opened),
            Err(error) => launch_error = Some(error),
        }
    }
    if handlers.apps.len() > usize::from(handlers.default.is_some()) || !handlers.others.is_empty()
    {
        return Ok(OpenResult::Choose {
            entry: entry.clone(),
            handlers,
        });
    }
    Err(launch_error.unwrap_or_else(|| "No app can open this file".to_owned()))
}

/// Finds the content type, default app and alternatives for `entry`.
pub fn resolve(entry: &Entry) -> Handlers {
    let mime = detect_mime(entry);
    let (default_id, registered) = query_gio_mime(&mime);
    let desktops = load_desktops();
    let mut default = None;
    let mut apps = Vec::new();
    let mut others = Vec::new();
    for desktop in &desktops {
        let is_default = default_id.as_deref() == Some(desktop.id.as_str());
        let matches = is_default
            || registered.iter().any(|id| id == &desktop.id)
            || desktop
                .mime_types
                .iter()
                .any(|pattern| mime_matches(pattern, &mime));
        let entry = desktop.app();
        if is_default {
            default = Some(entry.clone());
        }
        if matches && (is_default || !desktop.no_display) {
            apps.push(entry);
        } else if !matches && !desktop.no_display && desktop.id != FILES_DESKTOP {
            others.push(entry);
        }
    }
    let default_id = default.as_ref().map(|app| app.id.clone());
    apps.sort_by(|a, b| {
        let a_default = default_id.as_deref() == Some(a.id.as_str());
        let b_default = default_id.as_deref() == Some(b.id.as_str());
        b_default
            .cmp(&a_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    others.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Handlers {
        mime,
        default,
        apps,
        others,
    }
}

/// Runs a desktop entry with `uri` and returns once GIO accepts the launch.
pub fn launch(desktop: &Path, uri: &str) -> Result<(), String> {
    let out = Command::new("gio")
        .arg("launch")
        .arg(desktop)
        .arg(uri)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("gio: {error}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(first_line(&out.stderr))
    }
}

const FILES_DESKTOP: &str = "io.github.coffeecode3d.Files.desktop";

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Command failed");
    line.trim_start_matches("gio: ").to_owned()
}

// ---------------------------------------------------------------- content type

/// The content type GIO sees, falling back to the name's extension when the
/// file cannot be queried (or is just a bag of bytes by name).
fn detect_mime(entry: &Entry) -> String {
    if entry.is_dir {
        return "inode/directory".to_owned();
    }
    if let Ok(out) = Command::new("gio")
        .args(["info", "-a", "standard::content-type", &entry.uri])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let Some(value) = line.trim().strip_prefix("standard::content-type:") else {
                continue;
            };
            let value = value.trim();
            if !value.is_empty() && value != "application/octet-stream" {
                return value.to_owned();
            }
        }
    }
    mime_from_name(&entry.name)
}

pub fn mime_from_name(name: &str) -> String {
    if name.starts_with('.') && !name[1..].contains('.') {
        return "text/plain".to_owned();
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" | "svgz" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" | "heif" => "image/heic",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mpg" | "mpeg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "ogv" => "video/ogg",
        "m2ts" => "video/mp2t",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/x-wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "txt" | "log" | "text" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "rs" => "text/x-rust",
        "py" => "text/x-python",
        "js" | "mjs" => "text/javascript",
        "ts" => "text/x-typescript",
        "c" => "text/x-csrc",
        "h" => "text/x-chdr",
        "cpp" | "cc" | "cxx" => "text/x-c++src",
        "json" | "jsonc" => "application/json",
        "toml" => "application/toml",
        "yaml" | "yml" => "application/yaml",
        "sh" | "bash" | "zsh" => "application/x-shellscript",
        "css" => "text/css",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "csv" => "text/csv",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "xz" => "application/x-xz",
        "bz2" => "application/x-bzip2",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "zst" => "application/zstd",
        "apk" => "application/vnd.android.package-archive",
        "epub" => "application/epub+zip",
        _ => return "application/octet-stream".to_owned(),
    };
    mime.to_owned()
}

fn is_text_like(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-shellscript"
                | "application/x-sh"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/x-zerosize"
        )
        || mime.ends_with("+xml")
        || mime.ends_with("+json")
}

fn mime_matches(pattern: &str, mime: &str) -> bool {
    if pattern == mime {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        if mime.starts_with(&format!("{prefix}/")) {
            return true;
        }
        if prefix == "text" && is_text_like(mime) {
            return true;
        }
    }
    // GIO treats text-ish application types as subclasses of text/plain, so
    // a plain text editor is registered for them even without `text/*`.
    pattern == "text/plain" && is_text_like(mime)
}

// ---------------------------------------------------------------- GIO mime

fn query_gio_mime(mime: &str) -> (Option<String>, Vec<String>) {
    let out = Command::new("gio")
        .args(["mime", mime])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output();
    let Ok(out) = out else {
        return (None, Vec::new());
    };
    let (mut default, mut registered) = (None, Vec::new());
    let mut section = "";
    for raw in String::from_utf8_lossy(&out.stdout).lines() {
        let line = raw.trim();
        if line.starts_with("Default application") {
            if let Some((_, id)) = line.rsplit_once(':') {
                let id = id.trim();
                if id.ends_with(".desktop") {
                    default = Some(id.to_owned());
                }
            }
        } else if line.starts_with("No default") {
            default = None;
        } else if line.starts_with("Registered applications") {
            section = "registered";
        } else if line.starts_with("Recommended applications") {
            section = "recommended";
        } else if section == "registered" && line.ends_with(".desktop") {
            registered.push(line.to_owned());
        }
    }
    (default, registered)
}

// ---------------------------------------------------------------- desktop files

impl Desktop {
    fn app(&self) -> AppEntry {
        AppEntry {
            id: self.id.clone(),
            name: self.name.clone(),
            path: self.path.clone(),
        }
    }
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| vfs::home().map(|home| home.join(".local/share")));
    if let Some(dir) = data_home {
        dirs.push(dir.join("applications"));
    }
    let data_dirs =
        env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
    for dir in data_dirs
        .split(':')
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
    {
        let dir = PathBuf::from(dir).join("applications");
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn load_desktops() -> Vec<Desktop> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in application_dirs() {
        scan_desktops(&dir, "", 0, &mut seen, &mut out);
    }
    out
}

fn scan_desktops(
    dir: &Path,
    prefix: &str,
    depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<Desktop>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for child in entries.flatten() {
        let path = child.path();
        let name = child.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let prefix = format!("{prefix}{name}-");
            scan_desktops(&path, &prefix, depth + 1, seen, out);
        } else if name.ends_with(".desktop") {
            let id = format!("{prefix}{name}");
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(desktop) = parse_desktop(&path, id) {
                out.push(desktop);
            }
        }
    }
}

fn parse_desktop(path: &Path, id: String) -> Option<Desktop> {
    let text = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut opened_entry = false;
    let mut kind = None;
    let mut name = None;
    let mut localized = None;
    let mut exec = None;
    let mut try_exec = None;
    let mut mime_types = Vec::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut terminal = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if line == "[Desktop Entry]" {
                if opened_entry {
                    break;
                }
                in_entry = true;
                opened_entry = true;
            } else {
                in_entry = false;
            }
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Type" => kind = Some(value.trim().to_owned()),
            "Name" => name = Some(value.trim().to_owned()),
            "Exec" => exec = Some(value.trim().to_owned()),
            "TryExec" => try_exec = Some(value.trim().to_owned()),
            "MimeType" => {
                mime_types = value
                    .split(';')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "NoDisplay" => no_display = value.trim() == "true",
            "Hidden" => hidden = value.trim() == "true",
            "Terminal" => terminal = value.trim() == "true",
            other => {
                if localized.is_none() && other.starts_with("Name[") {
                    localized = Some(value.trim().to_owned());
                }
            }
        }
    }
    if kind.as_deref() != Some("Application")
        || hidden
        || terminal
        || exec.is_none_or(|exec| exec.is_empty())
    {
        return None;
    }
    if let Some(try_exec) = try_exec.filter(|value| !value.is_empty())
        && !command_exists(&try_exec)
    {
        return None;
    }
    let name = name.or(localized).filter(|name| !name.is_empty())?;
    Some(Desktop {
        id,
        path: path.to_path_buf(),
        name,
        mime_types,
        no_display,
    })
}

fn command_exists(command: &str) -> bool {
    let executable = |path: &Path| {
        fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    if command.contains('/') {
        return executable(Path::new(command));
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|dir| executable(&dir.join(command)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_and_text_family_match() {
        assert!(mime_matches("video/*", "video/mp4"));
        assert!(mime_matches("image/*", "image/svg+xml"));
        assert!(mime_matches("text/plain", "text/x-rust"));
        assert!(mime_matches("text/plain", "application/json"));
        assert!(!mime_matches("video/*", "audio/mpeg"));
        assert!(!mime_matches("text/plain", "application/zip"));
    }

    #[test]
    fn desktop_parser_reads_only_the_main_section() {
        let dir = env::temp_dir().join(format!("files-desktop-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.desktop");
        fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Sample\nExec=sample %U\nMimeType=video/mp4;\n\n[Desktop Action new-window]\nName=New Window\nExec=sample --new-window\n",
        )
        .unwrap();
        let desktop = parse_desktop(&file, "sample.desktop".to_owned()).unwrap();
        assert_eq!(desktop.name, "Sample");
        assert_eq!(desktop.mime_types, vec!["video/mp4".to_owned()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_from_grid_apps_are_kept_for_defaults() {
        let dir = env::temp_dir().join(format!("files-desktop-test-hidden-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hidden.desktop");
        fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=true %f\nNoDisplay=true\nMimeType=application/zip;\n",
        )
        .unwrap();
        let desktop = parse_desktop(&file, "hidden.desktop".to_owned()).unwrap();
        assert!(desktop.no_display);
        assert_eq!(desktop.mime_types, vec!["application/zip".to_owned()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn name_mime_fallback_knows_common_kinds() {
        assert_eq!(mime_from_name("photo.JPG"), "image/jpeg");
        assert_eq!(mime_from_name("clip.mp4"), "video/mp4");
        assert_eq!(mime_from_name("notes.md"), "text/markdown");
        assert_eq!(mime_from_name("mystery.xyz"), "application/octet-stream");
    }
}
