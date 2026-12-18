//! Settings kept in `$XDG_CONFIG_HOME/audio-share/gpui.conf`.

use std::path::PathBuf;

#[derive(Clone)]
pub struct Saved {
    pub host: String,
    pub port: String,
    pub device: String,
    pub volume: f32,
    pub muted: bool,
    pub latency: u32,
    pub retry_delay: u32,
    pub auto_reconnect: bool,
    pub wallpaper_background: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: "65530".into(),
            device: "default".into(),
            volume: 1.0,
            muted: false,
            latency: 200,
            retry_delay: 2,
            auto_reconnect: true,
            wallpaper_background: false,
        }
    }
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("audio-share").join("gpui.conf"))
}

impl Saved {
    pub fn load() -> Self {
        let mut saved = Self::default();
        let Some(text) = path().and_then(|path| std::fs::read_to_string(path).ok()) else {
            return saved;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "host" => saved.host = value.to_owned(),
                "port" => saved.port = value.to_owned(),
                "device" => saved.device = value.to_owned(),
                "volume" => saved.volume = value.parse().unwrap_or(1.0),
                "muted" => saved.muted = value == "true",
                "latency" => saved.latency = value.parse().unwrap_or(200),
                "retry_delay" => saved.retry_delay = value.parse().unwrap_or(2),
                "auto_reconnect" => saved.auto_reconnect = value != "false",
                "wallpaper_background" => saved.wallpaper_background = value == "true",
                _ => {}
            }
        }
        if saved.device.is_empty() {
            saved.device = "default".into();
        }
        saved
    }

    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let device = if self.device.is_empty() {
            "default"
        } else {
            self.device.as_str()
        };
        let text = format!(
            "host={}\nport={}\ndevice={}\nvolume={}\nmuted={}\nlatency={}\nretry_delay={}\nauto_reconnect={}\nwallpaper_background={}\n",
            self.host,
            self.port,
            device,
            self.volume,
            self.muted,
            self.latency,
            self.retry_delay,
            self.auto_reconnect,
            self.wallpaper_background
        );
        let _ = std::fs::write(path, text);
    }
}
