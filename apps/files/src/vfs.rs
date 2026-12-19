//! The file system under the app: local folders read directly, network
//! shares and other backends through GIO / GVfs, and the trash in its own
//! place. Everything blocking runs on the background executor; the UI only
//! gets the results.

use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Where the window is looking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// A local folder.
    Path(PathBuf),
    /// A GIO URI: a mounted share, a network place, a device.
    Uri(String),
    /// The trash, listed from the user's trash folder.
    Trash,
    /// The page of saved network shares.
    Network,
}

impl Location {
    pub fn from_arg(arg: &str) -> Self {
        let arg = arg.strip_prefix("file://").unwrap_or(arg);
        if arg == "trash" || arg == "trash:///" {
            Location::Trash
        } else if arg == "network:///" {
            Location::Network
        } else if arg.contains("://") {
            Location::Uri(arg.to_owned())
        } else {
            let expanded = if arg == "~" {
                home().unwrap_or_else(|| PathBuf::from(arg))
            } else if let Some(rest) = arg.strip_prefix("~/") {
                home()
                    .map(|home| home.join(rest))
                    .unwrap_or_else(|| PathBuf::from(arg))
            } else {
                PathBuf::from(arg)
            };
            let path = expanded;
            if path.is_file()
                && let Some(parent) = path.parent()
            {
                Location::Path(parent.to_path_buf())
            } else {
                Location::Path(path)
            }
        }
    }

    pub fn from_entry(entry: &Entry) -> Self {
        match &entry.path {
            Some(path) => Location::Path(path.clone()),
            None => Location::Uri(entry.uri.clone()),
        }
    }

    /// The URI GIO operations use.
    pub fn uri(&self) -> String {
        match self {
            Location::Path(path) => file_uri(path),
            Location::Uri(uri) => uri.clone(),
            Location::Trash => "trash:///".to_owned(),
            Location::Network => "network:///".to_owned(),
        }
    }

    /// A short name for the top bar.
    pub fn label(&self) -> String {
        match self {
            Location::Path(path) => {
                if Some(path.clone()) == home() {
                    "Home".to_owned()
                } else {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_owned())
                }
            }
            Location::Uri(uri) => uri
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|part| !part.is_empty() && !part.contains(':'))
                .map(decode)
                .unwrap_or_else(|| authority(uri).unwrap_or_else(|| "Network".to_owned())),
            Location::Trash => "Trash".to_owned(),
            Location::Network => "Network".to_owned(),
        }
    }

    /// The line under the name: the whole path, or the address.
    pub fn subtitle(&self) -> String {
        match self {
            Location::Path(path) => {
                let text = path.display().to_string();
                match home().and_then(|home| {
                    let home = home.display().to_string();
                    text.strip_prefix(home.as_str())
                        .map(|rest| format!("~{}", rest))
                }) {
                    Some(shortened) => shortened,
                    None => text,
                }
            }
            Location::Uri(uri) => uri.clone(),
            Location::Trash => "Deleted files".to_owned(),
            Location::Network => "Shares and servers".to_owned(),
        }
    }

    /// Where the back action goes when there is no history.
    pub fn parent(&self) -> Option<Location> {
        match self {
            Location::Path(path) => {
                if path == Path::new("/") {
                    None
                } else {
                    path.parent()
                        .map(|parent| Location::Path(parent.to_path_buf()))
                }
            }
            Location::Uri(uri) => {
                let trimmed = uri.trim_end_matches('/');
                let scheme_end = trimmed.find("://")? + 3;
                let cut = trimmed.rfind('/')?;
                if cut < scheme_end {
                    None
                } else {
                    Some(Location::Uri(trimmed[..cut].to_owned()))
                }
            }
            Location::Trash | Location::Network => None,
        }
    }

    /// The chain of places from the top to here, each one tappable.
    pub fn crumbs(&self) -> Vec<(String, Location)> {
        match self {
            Location::Path(path) => {
                let mut crumbs = vec![("/".to_owned(), Location::Path(PathBuf::from("/")))];
                let mut walked = PathBuf::new();
                for part in path.components() {
                    walked.push(part.as_os_str());
                    if walked == Path::new("/") {
                        continue;
                    }
                    let name = part.as_os_str().to_string_lossy().into_owned();
                    crumbs.push((name, Location::Path(walked.clone())));
                }
                crumbs
            }
            Location::Uri(uri) => {
                let trimmed = uri.trim_end_matches('/');
                let Some(scheme_end) = trimmed.find("://").map(|at| at + 3) else {
                    return vec![(trimmed.to_owned(), Location::Uri(trimmed.to_owned()))];
                };
                let mut crumbs = Vec::new();
                if let Some(host_end) = trimmed[scheme_end..].find('/').map(|at| at + scheme_end) {
                    let base = &trimmed[..host_end];
                    crumbs.push((
                        authority(base).unwrap_or_else(|| base.to_owned()),
                        Location::Uri(base.to_owned()),
                    ));
                    let mut walked = base.to_owned();
                    for part in trimmed[host_end + 1..].split('/') {
                        if part.is_empty() {
                            continue;
                        }
                        walked.push('/');
                        walked.push_str(part);
                        crumbs.push((decode(part), Location::Uri(walked.clone())));
                    }
                } else {
                    crumbs.push((
                        authority(trimmed).unwrap_or_else(|| trimmed.to_owned()),
                        Location::Uri(trimmed.to_owned()),
                    ));
                }
                crumbs
            }
            Location::Trash => vec![("Trash".to_owned(), Location::Trash)],
            Location::Network => vec![("Network".to_owned(), Location::Network)],
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

impl Location {
    /// What the location field edits: a real path or URI.
    pub fn display(&self) -> String {
        match self {
            Location::Path(path) => path.display().to_string(),
            Location::Uri(uri) => uri.clone(),
            Location::Trash => "trash:///".to_owned(),
            Location::Network => "network:///".to_owned(),
        }
    }
}

/// One file, folder or link.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// What GIO calls it; also unique within a folder.
    pub uri: String,
    /// A local path, when there is one: everything local, and files on a
    /// mounted share through their GVfs path when GIO gives one.
    pub path: Option<PathBuf>,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub content_type: String,
    pub hidden: bool,
    /// For something in the trash: where it came from.
    pub original: Option<PathBuf>,
}

impl Entry {
    fn new(name: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            uri: uri.into(),
            path: None,
            is_dir: false,
            is_symlink: false,
            size: 0,
            modified: None,
            content_type: "application/octet-stream".to_owned(),
            hidden: false,
            original: None,
        }
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".local/share")))
}

pub fn cache_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".cache")))
}

pub fn trash_files() -> Option<PathBuf> {
    data_home().map(|dir| dir.join("Trash/files"))
}

fn trash_info() -> Option<PathBuf> {
    data_home().map(|dir| dir.join("Trash/info"))
}

// ---------------------------------------------------------------- URIs

/// `name` as one URI path segment.
pub fn encode(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A percent-encoded URI segment as text.
pub fn decode(part: &str) -> String {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut ix = 0;
    while ix < bytes.len() {
        if bytes[ix] == b'%' && ix + 2 < bytes.len() {
            let high = (bytes[ix + 1] as char).to_digit(16);
            let low = (bytes[ix + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                ix += 3;
                continue;
            }
        }
        out.push(bytes[ix]);
        ix += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::from("file://");
    for (ix, part) in text.split('/').enumerate() {
        if ix > 0 {
            out.push('/');
        }
        out.push_str(&encode(part));
    }
    out
}

pub fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = rest.split('/').map(decode).collect::<Vec<_>>().join("/");
    Some(PathBuf::from(decoded))
}

/// `parent` URI and a child's name, encoded.
pub fn join_uri(parent: &str, name: &str) -> String {
    let base = parent.trim_end_matches('/');
    format!("{base}/{}", encode(name))
}

fn authority(uri: &str) -> Option<String> {
    let rest = &uri[uri.find("://")? + 3..];
    let host = rest.split('/').next().unwrap_or(rest);
    host.split('@')
        .next_back()
        .map(|host| host.split(':').next().unwrap_or(host).to_owned())
        .filter(|host| !host.is_empty())
}

// ---------------------------------------------------------------- listing

/// The folder's children, unsorted, hidden ones included.
pub fn list(location: &Location) -> Result<Vec<Entry>, String> {
    match location {
        Location::Path(path) => list_path(path),
        Location::Uri(uri) => list_remote(uri),
        Location::Trash => list_trash(),
        Location::Network => Ok(Vec::new()),
    }
}

fn list_path(path: &Path) -> Result<Vec<Entry>, String> {
    let read = fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut entries = Vec::new();
    for child in read.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let full = child.path();
        let link = fs::symlink_metadata(&full).ok();
        let meta = fs::metadata(&full).ok();
        let mut entry = Entry::new(name.clone(), file_uri(&full));
        entry.path = Some(full);
        entry.is_symlink = link.as_ref().is_some_and(|meta| meta.is_symlink());
        entry.is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
        entry.size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
        entry.modified = meta
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|age| age.as_secs());
        entry.content_type = content_type(&name, entry.is_dir).to_owned();
        entry.hidden = name.starts_with('.');
        entries.push(entry);
    }
    Ok(entries)
}

fn list_remote(uri: &str) -> Result<Vec<Entry>, String> {
    const ATTRS: &str = "standard::type,standard::size,standard::content-type,time::modified,standard::is-hidden,standard::is-symlink";
    let out = Command::new("gio")
        .args(["list", "-u", "-a", ATTRS, uri])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("gio: {error}"))?;
    if !out.status.success() {
        return Err(first_line(&out.stderr));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(4, '\t');
        let Some(child_uri) = fields.next().filter(|uri| !uri.is_empty()) else {
            continue;
        };
        let size = fields
            .next()
            .and_then(|size| size.trim().parse().ok())
            .unwrap_or(0);
        let kind = fields.next().unwrap_or("").trim();
        let attrs = fields.next().unwrap_or("");
        let name = child_uri
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .map(decode)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| child_uri.to_owned());
        let mut entry = Entry::new(name.clone(), child_uri);
        entry.path = path_from_uri(child_uri);
        entry.size = size;
        entry.is_dir = kind.contains("directory");
        entry.is_symlink = kind.contains("symbolic link");
        entry.hidden = name.starts_with('.');
        entry.content_type = content_type(&name, entry.is_dir).to_owned();
        for pair in attrs.split_whitespace() {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match key {
                "standard::content-type" => entry.content_type = value.to_owned(),
                "time::modified" => entry.modified = value.parse().ok(),
                "standard::is-hidden" => entry.hidden |= value.eq_ignore_ascii_case("true"),
                "standard::is-symlink" => entry.is_symlink |= value.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn list_trash() -> Result<Vec<Entry>, String> {
    let files = trash_files().ok_or("No trash folder")?;
    let info = trash_info().unwrap_or_default();
    let read = match fs::read_dir(&files) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", files.display())),
    };
    let mut entries = Vec::new();
    for child in read.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let full = child.path();
        let meta = fs::metadata(&full).ok();
        let mut entry = Entry::new(name.clone(), file_uri(&full));
        entry.path = Some(full);
        entry.is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
        entry.size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
        entry.modified = meta
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|age| age.as_secs());
        entry.content_type = content_type(&name, entry.is_dir).to_owned();
        entry.original = fs::read_to_string(info.join(format!("{name}.trashinfo")))
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("Path="))
                    .map(|path| PathBuf::from(decode(path)))
            });
        entries.push(entry);
    }
    Ok(entries)
}

/// A content type from a name, for local files GIO does not describe.
pub fn content_type(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "inode/directory";
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif"
        | "heic" | "jxl" | "svg" | "pnm" | "qoi" => "image/unknown",
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "3gp" | "ts" | "ogv" => {
            "video/unknown"
        }
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "audio/unknown",
        "pdf" => "application/pdf",
        "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" => "application/zip",
        "txt" | "md" | "log" | "rs" | "py" | "js" | "c" | "h" | "cpp" | "json" | "toml"
        | "yaml" | "yml" | "sh" | "css" | "html" | "xml" => "text/plain",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------- commands

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Command failed");
    line.trim_start_matches("gio: ").to_owned()
}

fn run_gio(args: &[&str]) -> Result<(), String> {
    let out = Command::new("gio")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("gio: {error}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(first_line(&out.stderr))
    }
}

/// Opens `uri` with whatever handles it, without waiting for it.
pub fn open(uri: &str) -> Result<(), String> {
    Command::new("gio")
        .args(["open", uri])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("gio: {error}"))
}

/// Copies each entry into `destination`, a folder. GIO copies one file at a
/// time, so folders are walked here and recreated on the other side.
pub fn copy_entries(sources: &[Entry], destination: &str) -> Result<(), String> {
    for entry in sources {
        copy_one(entry, destination)?;
    }
    Ok(())
}

fn copy_one(entry: &Entry, destination: &str) -> Result<(), String> {
    if !entry.is_dir {
        return run_gio(&["copy", &entry.uri, destination]);
    }
    let target = join_uri(destination, &entry.name);
    if let Err(error) = run_gio(&["mkdir", &target])
        && !error.to_lowercase().contains("exist")
    {
        return Err(error);
    }
    for child in list(&Location::from_entry(entry))? {
        copy_one(&child, &target)?;
    }
    Ok(())
}

/// Moves each entry into `destination`, a folder. A folder moved across
/// file systems falls back to a copy and a delete.
pub fn move_entries(sources: &[Entry], destination: &str) -> Result<(), String> {
    for entry in sources {
        match run_gio(&["move", &entry.uri, destination]) {
            Ok(()) => {}
            Err(error) if error.to_lowercase().contains("recursively") => {
                copy_one(entry, destination)?;
                remove(&[entry.uri.clone()])?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub fn mkdir(parent: &str, name: &str) -> Result<(), String> {
    let target = join_uri(parent, name);
    run_gio(&["mkdir", &target])
}

pub fn rename(uri: &str, new_name: &str) -> Result<(), String> {
    run_gio(&["rename", uri, new_name])
}

pub fn trash(uris: &[String]) -> Result<(), String> {
    if uris.is_empty() {
        return Ok(());
    }
    let mut args = vec!["trash"];
    args.extend(uris.iter().map(String::as_str));
    run_gio(&args)
}

pub fn remove(uris: &[String]) -> Result<(), String> {
    if uris.is_empty() {
        return Ok(());
    }
    let mut args = vec!["remove", "-f"];
    args.extend(uris.iter().map(String::as_str));
    run_gio(&args)
}

/// The bytes behind an entry, local or through GVfs.
pub fn read_bytes(entry: &Entry) -> Result<Vec<u8>, String> {
    if let Some(path) = &entry.path {
        return fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
    }
    let out = Command::new("gio")
        .args(["cat", &entry.uri])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("gio: {error}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(first_line(&out.stderr))
    }
}

/// Moves something out of the trash back where it came from.
pub fn restore(entry: &Entry) -> Result<(), String> {
    let Some(original) = &entry.original else {
        return Err("Its original place is not known".to_owned());
    };
    let Some(files) = trash_files() else {
        return Err("No trash folder".to_owned());
    };
    let source = files.join(&entry.name);
    if original.exists() {
        return Err(format!("{} already exists", original.display()));
    }
    if let Some(parent) = original.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if fs::rename(&source, original).is_err() {
        copy_path(&source, original)?;
        fs::remove_file(&source)
            .or_else(|_| fs::remove_dir_all(&source))
            .map_err(|error| error.to_string())?;
    }
    if let Some(info) = trash_info() {
        let _ = fs::remove_file(info.join(format!("{}.trashinfo", entry.name)));
    }
    Ok(())
}

fn copy_path(source: &Path, destination: &Path) -> Result<(), String> {
    if source.is_dir() {
        fs::create_dir_all(destination).map_err(|error| error.to_string())?;
        for child in fs::read_dir(source)
            .map_err(|error| error.to_string())?
            .flatten()
        {
            copy_path(&child.path(), &destination.join(child.file_name()))?;
        }
    } else {
        fs::copy(source, destination).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn empty_trash() -> Result<(), String> {
    let Some(files) = trash_files() else {
        return Err("No trash folder".to_owned());
    };
    for dir in [Some(files), trash_info()].into_iter().flatten() {
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        for child in read.flatten() {
            let path = child.path();
            let result = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            result.map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- mounts

/// What to mount, and the answers to give GIO's questions. Nothing is
/// written down; the address alone is remembered.
#[derive(Clone, Debug, Default)]
pub struct MountSpec {
    pub uri: String,
    pub username: String,
    pub password: String,
    pub anonymous: bool,
}

/// Mounts `spec.uri`, answering the password and host-key questions GIO
/// asks on the terminal. Runs `gio mount` and talks to it, so it blocks:
/// call it from the background executor.
pub fn mount(spec: &MountSpec) -> Result<(), String> {
    let mut command = Command::new("gio");
    command.arg("mount");
    if spec.anonymous {
        command.arg("-a");
    }
    command.arg(&spec.uri);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("gio: {error}"))?;
    let mut input = child.stdin.take().ok_or("gio: no stdin")?;
    let mut streams: Vec<Box<dyn Read + Send>> = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        streams.push(Box::new(stdout));
    }
    if let Some(stderr) = child.stderr.take() {
        streams.push(Box::new(stderr));
    }
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    for mut stream in streams {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 1024];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if sender.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    drop(sender);

    let deadline = Instant::now() + Duration::from_secs(45);
    let mut seen = String::new();
    let mut answered_at: usize = 0;
    let mut answers = 0;
    loop {
        if Instant::now() > deadline {
            let _ = child.kill();
            return Err("Connecting took too long".to_owned());
        }
        match receiver.recv_timeout(Duration::from_millis(120)) {
            Ok(chunk) => seen.push_str(&String::from_utf8_lossy(&chunk)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if seen.len() > 12000 {
            let cut = seen.len() - 6000;
            seen.drain(..cut);
            answered_at = answered_at.saturating_sub(cut);
        }
        if let Ok(Some(status)) = child.try_wait() {
            while let Ok(chunk) = receiver.try_recv() {
                seen.push_str(&String::from_utf8_lossy(&chunk));
            }
            return if status.success() {
                Ok(())
            } else {
                let reason = last_words(&seen);
                if reason.to_lowercase().contains("already mounted") {
                    Ok(())
                } else {
                    Err(reason)
                }
            };
        }
        if seen.len() > answered_at
            && let Some(answer) = answer_for(&seen[answered_at..].to_lowercase(), spec)
        {
            let _ = input.write_all(answer.as_bytes());
            let _ = input.flush();
            answered_at = seen.len();
            answers += 1;
            if answers > 12 {
                let _ = child.kill();
                return Err("Too many questions from the server".to_owned());
            }
        }
    }
}

fn answer_for(tail: &str, spec: &MountSpec) -> Option<String> {
    if tail.contains("choice:") || tail.contains("log in anyway") {
        return Some("1\n".to_owned());
    }
    if tail.contains("password") || tail.contains("passphrase") {
        return Some(format!("{}\n", spec.password));
    }
    if tail.contains("domain") {
        return Some("\n".to_owned());
    }
    if tail.contains("username") || tail.contains("user:") || tail.contains("login:") {
        return Some(format!("{}\n", spec.username));
    }
    if tail.contains("share:") {
        return Some("\n".to_owned());
    }
    None
}

fn last_words(seen: &str) -> String {
    let line = seen
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .next_back()
        .unwrap_or("Could not connect");
    let line = line.trim_start_matches("gio: ");
    if line.len() > 180 {
        format!("{}…", &line[..180])
    } else {
        line.to_owned()
    }
}

pub fn unmount(uri: &str) -> Result<(), String> {
    run_gio(&["mount", "-u", uri])
}
