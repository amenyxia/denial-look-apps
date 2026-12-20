//! Moving photos to the freedesktop.org trash through GIO's `gio trash`, the
//! same trash Files browses and restores from.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn encode(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn file_uri(path: &Path) -> String {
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

/// Moves `paths` to the user's trash. Blocks; call from the background
/// executor.
pub fn trash(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let uris: Vec<String> = paths.iter().map(|path| file_uri(path)).collect();
    let mut args = vec!["trash", "--"];
    args.extend(uris.iter().map(String::as_str));
    let out = Command::new("gio")
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("gio: {error}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Couldn't move to Trash");
    Err(line.trim_start_matches("gio: ").to_owned())
}
