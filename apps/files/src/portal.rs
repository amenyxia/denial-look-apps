//! The system file chooser, served over the Desktop Portal.
//!
//! Apps ask `org.freedesktop.portal.FileChooser` for a file or folder and
//! xdg-desktop-portal routes that to whichever backend `denial-portals.conf`
//! prefers. This module is that backend: `org.freedesktop.impl.portal.FileChooser`
//! on the session bus, with a phone-friendly picker drawn by the Files UI.
//!
//! The bus lives on its own thread. Each request is handed to the foreground
//! picker window through a channel, and the picker replies when the user
//! chooses something, cancels, closes the window, or the caller closes the
//! portal request. The waiting D-Bus method returns the normalised `file://`
//! URIs in the portal's response vardict.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::launcher;
use crate::vfs::{self, Entry};

pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.files";
const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    OpenFile,
    SaveFile,
    SaveFiles,
}

impl Kind {
    /// The window title when the caller did not give one.
    pub fn default_title(self) -> &'static str {
        match self {
            Kind::OpenFile => "Open",
            Kind::SaveFile => "Save file",
            Kind::SaveFiles => "Save files",
        }
    }

    pub fn default_accept(self) -> &'static str {
        match self {
            Kind::OpenFile => "Open",
            Kind::SaveFile => "Save",
            Kind::SaveFiles => "Save here",
        }
    }
}

/// One filter the app offers: a heading and its glob/MIME rules. A rule type
/// of 0 is a case-sensitive glob pattern, 1 is a MIME type (subtype wildcards
/// allowed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<(u32, String)>,
}

/// A combo box or boolean choice offered by the caller. An empty `options`
/// list is a boolean choice using `"true"` and `"false"`.
#[derive(Clone, Debug)]
pub struct ChoiceSpec {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

/// The options the daemon passes to the backend, parsed defensively: anything
/// missing or malformed simply leaves its default in place.
#[derive(Clone, Debug)]
pub struct Options {
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<Filter>,
    pub current_filter: Option<Filter>,
    pub choices: Vec<ChoiceSpec>,
    pub current_folder: Option<PathBuf>,
    pub current_name: Option<String>,
    pub current_file: Option<PathBuf>,
    pub files: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            accept_label: None,
            multiple: false,
            directory: false,
            filters: Vec::new(),
            current_filter: None,
            choices: Vec::new(),
            current_folder: None,
            current_name: None,
            current_file: None,
            files: Vec::new(),
        }
    }
}

/// What the picker gives back to the waiting portal call.
#[derive(Clone, Debug)]
pub struct Selection {
    pub uris: Vec<String>,
    /// `(choice id, selected option id)` in the order the caller passed them.
    pub choices: Vec<(String, String)>,
    /// The active filter, when one was shown or requested.
    pub current_filter: Option<Filter>,
}

#[derive(Clone, Debug)]
pub enum PortalResponse {
    Selected(Selection),
    Cancelled,
}

/// The picker's end of a request's reply channel. The first answer wins;
/// further answers (a window-close callback after Confirm, say) are ignored.
pub struct PickerReply {
    inner: Arc<Mutex<Option<async_channel::Sender<PortalResponse>>>>,
}

impl Drop for PickerReply {
    fn drop(&mut self) {
        // No picker ever answered (or the window was dropped without going
        // through cancel): tell the waiting method the dialog is gone.
        self.cancel();
    }
}

impl PickerReply {
    fn new(sender: async_channel::Sender<PortalResponse>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Some(sender))),
        }
    }

    pub fn send(&self, response: PortalResponse) {
        let sender = self.inner.lock().ok().and_then(|mut slot| slot.take());
        if let Some(sender) = sender {
            let _ = sender.try_send(response);
        }
    }

    pub fn cancel(&self) {
        self.send(PortalResponse::Cancelled);
    }
}

/// A chooser request travelling from the bus thread to the UI.
pub struct PortalRequest {
    pub kind: Kind,
    pub title: String,
    pub options: Options,
    pub reply: PickerReply,
    /// Fires when the caller closes its portal request; the picker window
    /// should go away.
    pub closed: async_channel::Receiver<()>,
}

// ------------------------------------------------------------------ parsing

fn take<T>(raw: &HashMap<String, OwnedValue>, key: &str) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    let value = raw.get(key)?;
    let copy = value.try_clone().ok()?;
    T::try_from(copy).ok()
}

fn nul_trimmed(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    &bytes[..end]
}

fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(nul_trimmed(bytes).to_vec()))
}

fn name_from_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(nul_trimmed(bytes)).into_owned()
}

fn normalize_input_path(path: PathBuf) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix("file://") {
        let _ = rest;
        return vfs::path_from_uri(&text);
    }
    Some(path)
}

fn option_path(raw: &HashMap<String, OwnedValue>, key: &str) -> Option<PathBuf> {
    // The portal passes byte arrays; strings (including file:// URIs) are
    // accepted too just in case a different daemon folds an already-resolved
    // path into a string.
    if let Some(bytes) = take::<Vec<u8>>(raw, key) {
        return normalize_input_path(path_from_bytes(&bytes));
    }
    take::<String>(raw, key)
        .map(PathBuf::from)
        .and_then(normalize_input_path)
}

fn parse_filter((name, rules): (String, Vec<(u32, String)>)) -> Filter {
    Filter { name, rules }
}

pub fn parse_options(kind: Kind, raw: &HashMap<String, OwnedValue>) -> Options {
    let mut options = Options {
        accept_label: take::<String>(raw, "accept_label").filter(|label| !label.is_empty()),
        multiple: take::<bool>(raw, "multiple").unwrap_or(false),
        directory: take::<bool>(raw, "directory").unwrap_or(false),
        current_filter: take::<(String, Vec<(u32, String)>)>(raw, "current_filter").map(parse_filter),
        current_folder: option_path(raw, "current_folder"),
        current_name: take::<String>(raw, "current_name").filter(|name| !name.is_empty()),
        ..Options::default()
    };
    if let Some(filters) = take::<Vec<(String, Vec<(u32, String)>)>>(raw, "filters") {
        options.filters = filters.into_iter().map(parse_filter).collect();
    }
    if let Some(choices) =
        take::<Vec<(String, String, Vec<(String, String)>, String)>>(raw, "choices")
    {
        options.choices = choices
            .into_iter()
            .map(|(id, label, options, initial)| ChoiceSpec {
                id,
                label,
                options,
                initial,
            })
            .collect();
    }
    match kind {
        Kind::OpenFile => {
            options.current_name = None;
            options.current_file = None;
            options.files.clear();
            if options.directory {
                // File type filters have no meaning for a folder picker.
                options.filters.clear();
                options.current_filter = None;
            }
        }
        Kind::SaveFile => {
            options.current_file = option_path(raw, "current_file");
            options.multiple = false;
            options.directory = false;
            options.files.clear();
        }
        Kind::SaveFiles => {
            options.current_name = None;
            options.current_file = None;
            options.multiple = false;
            options.directory = true;
            options.filters.clear();
            options.current_filter = None;
            if let Some(files) = take::<Vec<Vec<u8>>>(raw, "files") {
                options.files = files.iter().map(|bytes| name_from_bytes(bytes)).collect();
            }
        }
    }
    options
}

// ------------------------------------------------------------------ results

fn owned(value: Value<'_>) -> Result<OwnedValue, zbus::zvariant::Error> {
    OwnedValue::try_from(value)
}

fn results_for(kind: Kind, selection: Selection) -> Result<HashMap<String, OwnedValue>, zbus::zvariant::Error> {
    let mut results: HashMap<String, OwnedValue> = HashMap::new();
    results.insert("uris".to_owned(), owned(Value::from(selection.uris))?);
    if !selection.choices.is_empty() {
        let choices: Vec<(String, String)> = selection.choices;
        results.insert("choices".to_owned(), owned(Value::from(choices))?);
    }
    if kind != Kind::SaveFiles
        && let Some(filter) = selection.current_filter
    {
        let filter: (String, Vec<(u32, String)>) = (filter.name, filter.rules);
        results.insert("current_filter".to_owned(), owned(Value::from(filter))?);
    }
    Ok(results)
}

// ------------------------------------------------------------------ filtering

/// A local file's type: the real type for files on a share, and a more
/// precise guess from the extension for local ones.
pub fn entry_mime(entry: &Entry) -> String {
    let content = entry.content_type.as_str();
    if content == "application/octet-stream" || content.ends_with("/unknown") {
        let guessed = launcher::mime_from_name(&entry.name);
        if guessed != "application/octet-stream" {
            return guessed;
        }
    }
    content.to_owned()
}

fn mime_matches(pattern: &str, mime: &str) -> bool {
    let (pt, ps) = match pattern.split_once('/') {
        Some(pair) => pair,
        None => return false,
    };
    let (mt, ms) = match mime.split_once('/') {
        Some(pair) => pair,
        None => return false,
    };
    if pt != "*" && !pt.eq_ignore_ascii_case(mt) {
        return false;
    }
    ps == "*" || ms.eq_ignore_ascii_case(ps)
}

/// Shell-style glob with `*`, `?` and `[...]` character classes. Matching is
/// case-sensitive, as the portal specifies for filter patterns.
fn glob_matches(pattern: &str, text: &str) -> bool {
    fn class(pattern: &str, ch: char) -> Option<(bool, usize)> {
        // pattern starts with '['. Returns (matched, bytes consumed incl. ']').
        let mut chars = pattern.char_indices();
        chars.next()?; // '['
        let mut negate = false;
        let mut rest = &pattern[1..];
        if let Some(stripped) = rest.strip_prefix('!').or_else(|| rest.strip_prefix('^')) {
            negate = true;
            rest = stripped;
        }
        let close = rest.find(']')?;
        let body = &rest[..close];
        let mut matched = false;
        let bytes = body.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            // Read one char from body.
            let mut end = i + 1;
            while end < bytes.len() && !body.is_char_boundary(end) {
                end += 1;
            }
            let Some(c) = body[start..].chars().next() else {
                break;
            };
            let c_len = c.len_utf8();
            end = start + c_len;
            if end + 1 < bytes.len() && bytes[end] == b'-' {
                // range
                let next_start = end + 1;
                if let Some(c2) = body[next_start..].chars().next() {
                    let next_end = next_start + c2.len_utf8();
                    if c <= ch && ch <= c2 {
                        matched = true;
                    }
                    i = next_end;
                    continue;
                }
            }
            if c == ch {
                matched = true;
            }
            let _ = end;
            i = start + c_len;
        }
        let consumed = 1 + close + 1;
        Some((matched != negate, consumed))
    }

    fn go(p: &str, t: &str) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        if let Some(rest) = p.strip_prefix('*') {
            // Collapse consecutive stars.
            let rest = rest.trim_start_matches('*');
            if rest.is_empty() {
                return true;
            }
            for (ix, _) in t.char_indices() {
                if go(rest, &t[ix..]) {
                    return true;
                }
            }
            return false;
        }
        let Some(pc) = p.chars().next() else {
            return t.is_empty();
        };
        if pc == '?' {
            return match t.chars().next() {
                Some(tc) => go(&p[1..], &t[tc.len_utf8()..]),
                None => false,
            };
        }
        if pc == '[' {
            let Some(&tc) = t.chars().next().as_ref() else {
                return false;
            };
            if let Some((matched, consumed)) = class(p, tc) {
                return matched && go(&p[consumed..], &t[tc.len_utf8()..]);
            }
        }
        match t.chars().next() {
            Some(tc) if tc == pc => go(&p[pc.len_utf8()..], &t[tc.len_utf8()..]),
            _ => false,
        }
    }

    go(pattern, text)
}

/// Whether a file matches any rule of the filter. Directories are always
/// allowed through elsewhere.
pub fn matches_filter(entry: &Entry, filter: &Filter) -> bool {
    if filter.rules.is_empty() {
        return true;
    }
    let mime = entry_mime(entry);
    filter.rules.iter().any(|(kind, pattern)| match kind {
        0 => glob_matches(pattern, &entry.name),
        1 => mime_matches(pattern, &mime),
        _ => false,
    })
}

// ------------------------------------------------------------------ the bus side

struct FileChooserIface {
    connection: zbus::Connection,
    requests: async_channel::Sender<PortalRequest>,
}

struct RequestIface {
    close: async_channel::Sender<()>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl RequestIface {
    async fn close(&self) {
        let _ = self.close.send(()).await;
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooserIface {
    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        4
    }

    #[zbus(out_args("response", "results"))]
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        self.serve(Kind::OpenFile, handle, app_id, parent_window, title, options)
            .await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        self.serve(Kind::SaveFile, handle, app_id, parent_window, title, options)
            .await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        self.serve(
            Kind::SaveFiles,
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }
}

fn fdo(error: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(error.to_string())
}

impl FileChooserIface {
    async fn serve(
        &self,
        kind: Kind,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        raw: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let options = parse_options(kind, &raw);

        // The method waits for the dialog. A Request object at the handle
        // path lets xdg-desktop-portal call Close() when the app goes away.
        let (close_tx, close_rx) = async_channel::unbounded::<()>();
        let server = self.connection.object_server();
        server
            .at(
                &handle,
                RequestIface {
                    close: close_tx,
                },
            )
            .await
            .map_err(fdo)?;

        let (reply_tx, reply_rx) = async_channel::bounded::<PortalResponse>(1);
        let request = PortalRequest {
            kind,
            title,
            options,
            reply: PickerReply::new(reply_tx),
            closed: close_rx.clone(),
        };
        let delivered = self.requests.send(request).await.is_ok();
        if !delivered {
            let _ = server.remove::<RequestIface, _>(&handle).await;
            return Ok((1, HashMap::new()));
        }

        // The foreground picker owns the close receiver: Request.Close() wakes
        // the window so it can disappear, and its reply settles this call. If
        // the window is dropped without answering, the reply sender closes too.
        let response = reply_rx.recv().await.ok();

        let _ = server.remove::<RequestIface, _>(&handle).await;

        match response {
            Some(PortalResponse::Selected(selection)) => match results_for(kind, selection) {
                Ok(results) => Ok((0, results)),
                Err(_) => Ok((1, HashMap::new())),
            },
            _ => Ok((1, HashMap::new())),
        }
    }
}

async fn run(requests: async_channel::Sender<PortalRequest>) {
    let Ok(connection) = zbus::Connection::session().await else {
        return;
    };
    let iface = FileChooserIface {
        connection: connection.clone(),
        requests,
    };
    if connection
        .object_server()
        .at(OBJECT_PATH, iface)
        .await
        .is_err()
    {
        return;
    }
    if connection.request_name(BUS_NAME).await.is_err() {
        return;
    }
    // The connection's executor handles incoming calls; just keep the
    // thread and connection alive for the life of the process.
    futures_lite::future::pending::<()>().await;
}

/// Start serving the FileChooser portal backend on a dedicated thread.
/// Returns quietly if there is no session bus or another Files instance
/// already owns the name.
pub fn spawn(requests: async_channel::Sender<PortalRequest>) {
    let _ = std::thread::Builder::new()
        .name("portal".into())
        .spawn(move || {
            async_io::block_on(run(requests));
        });
}

/// File name safety for SaveFile/SaveFiles: a single path component.
pub fn safe_name(name: &str) -> Option<&str> {
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    if name.contains('/') || name.contains('\0') {
        return None;
    }
    Some(name)
}

/// The `file://` URI for a local path, or `None` when the path cannot be
/// normalised into an absolute file URI.
pub fn local_uri(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    Some(vfs::file_uri(path))
}

/// Normalises a `file://` URI, or converts a local absolute path to one.
/// Anything else (another scheme, a relative path, malformed URI) is
/// discarded as the portal backend specification requires.
pub fn normalize_uri(uri: &str) -> Option<String> {
    if uri.starts_with("file://") {
        let path = vfs::path_from_uri(uri)?;
        return local_uri(&path);
    }
    let path = Path::new(uri);
    local_uri(path)
}
