//! Video player settings in `$XDG_CONFIG_HOME/video/config.conf`.

use std::path::PathBuf;

#[derive(Clone)]
pub struct Settings {
    pub render_width: u32,
    pub seek_step: f64,
    pub hwdec: bool,
    pub system_background: bool,
    pub scale_mode: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            render_width: 720,
            seek_step: 10.0,
            hwdec: true,
            system_background: false,
            scale_mode: "fit".into(),
        }
    }
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("video").join("config.conf"))
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        let Some(text) = path().and_then(|path| std::fs::read_to_string(path).ok()) else {
            return settings;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "render_width" => settings.render_width = value.parse().unwrap_or(720),
                "seek_step" => settings.seek_step = value.parse().unwrap_or(10.0),
                "hwdec" => settings.hwdec = value != "false",
                "system_background" => settings.system_background = value == "true",
                "scale_mode" => settings.scale_mode = value.to_owned(),
                _ => {}
            }
        }
        settings
    }

    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = format!(
            "render_width={}\nseek_step={}\nhwdec={}\nsystem_background={}\nscale_mode={}\n",
            self.render_width, self.seek_step, self.hwdec, self.system_background, self.scale_mode
        );
        let _ = std::fs::write(path, text);
    }
}
