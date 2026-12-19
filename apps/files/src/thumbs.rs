//! Thumbnails: decoded and scaled images (and video stills through ffmpeg)
//! cached as small PNGs on disk, keyed by the file's address, size and
//! modification time. The UI shows them with GPUI's resource image loader,
//! which caches the decoded result too.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::vfs::{self, Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether a thumbnail can be made for this entry.
pub fn kind(entry: &Entry) -> Option<Kind> {
    if entry.is_dir {
        return None;
    }
    let ext = extension(&entry.name);
    if matches!(
        ext.as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "ico"
            | "pnm"
            | "qoi"
            | "hdr"
            | "exr"
            | "dds"
            | "ff"
    ) || (entry.content_type.starts_with("image/")
        && ext != "svg"
        && ext != "heic"
        && ext != "jxl")
    {
        return Some(Kind::Image);
    }
    if entry.content_type.starts_with("video/")
        || matches!(
            ext.as_str(),
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "3gp" | "ts" | "ogv"
        )
    {
        return Some(Kind::Video);
    }
    None
}

fn hash(entry: &Entry) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |byte: u8| {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for byte in entry.uri.bytes() {
        eat(byte);
    }
    for byte in entry.modified.unwrap_or(0).to_le_bytes() {
        eat(byte);
    }
    for byte in entry.size.to_le_bytes() {
        eat(byte);
    }
    drop(eat);
    hash
}

fn cache_dir() -> Option<PathBuf> {
    vfs::cache_home().map(|dir| dir.join("files/thumbnails"))
}

/// Where this entry's thumbnail lives, whether or not it was made yet.
pub fn cache_path(entry: &Entry) -> Option<PathBuf> {
    cache_dir().map(|dir| dir.join(format!("{:016x}.png", hash(entry))))
}

fn write_thumbnail(path: &PathBuf, image: &image::DynamicImage) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let temp = path.with_extension("tmp");
    image
        .thumbnail(320, 320)
        .save_with_format(&temp, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())
}

fn ffmpeg_frame(input: &PathBuf, at: &str) -> Result<Vec<u8>, String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-ss", at, "-i"])
        .arg(input)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=320:320:force_original_aspect_ratio=decrease",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("ffmpeg: {error}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or("ffmpeg failed")
            .to_owned());
    }
    Ok(out.stdout)
}

/// Makes (or finds) the thumbnail for `entry` and returns its path. Blocks:
/// call it from the background executor.
pub fn generate(entry: &Entry) -> Result<PathBuf, String> {
    let target = cache_path(entry).ok_or("No cache folder")?;
    if target.is_file() {
        return Ok(target);
    }
    let kind = kind(entry).ok_or("No thumbnail for this kind of file")?;
    match kind {
        Kind::Image => {
            let bytes = vfs::read_bytes(entry)?;
            if bytes.len() > 96 * 1024 * 1024 {
                return Err("Too large to preview".to_owned());
            }
            let image = image::load_from_memory(&bytes).map_err(|error| error.to_string())?;
            write_thumbnail(&target, &image)?;
        }
        Kind::Video => {
            let (input, temporary) = match &entry.path {
                Some(path) => (path.clone(), None),
                None => {
                    if entry.size > 96 * 1024 * 1024 {
                        return Err("Too large to preview over the network".to_owned());
                    }
                    let bytes = vfs::read_bytes(entry)?;
                    let ext = extension(&entry.name);
                    let temp = target.with_extension(if ext.is_empty() {
                        "src".to_owned()
                    } else {
                        format!("src.{ext}")
                    });
                    fs::write(&temp, bytes).map_err(|error| error.to_string())?;
                    (temp.clone(), Some(temp))
                }
            };
            let frame = ffmpeg_frame(&input, "1")
                .or_else(|_| ffmpeg_frame(&input, "0"))
                .inspect_err(|_| {
                    if let Some(temp) = &temporary {
                        let _ = fs::remove_file(temp);
                    }
                })?;
            if let Some(temp) = &temporary {
                let _ = fs::remove_file(temp);
            }
            if frame.is_empty() {
                return Err("No frame to show".to_owned());
            }
            let image = image::load_from_memory(&frame).map_err(|error| error.to_string())?;
            write_thumbnail(&target, &image)?;
        }
    }
    Ok(target)
}
