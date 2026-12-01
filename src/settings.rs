//! User preferences, kept in a small `key = value` text file.

use std::path::PathBuf;

/// The order images in a folder are browsed in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    /// By name, with numbers in numeric order.
    #[default]
    Name,
    /// Most recently modified first.
    Date,
    /// Largest file first.
    Size,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Name, Sort::Date, Sort::Size];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Date => "Date",
            Sort::Size => "Size",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Frosted glass instead of a solid background.
    pub glass: bool,
    /// How see-through the glass is: 0 is solid, 1 is clear (blur only).
    pub transparency: f32,
    /// Show comics two pages at a time.
    pub spread: bool,
    /// Read comics right to left, as manga is printed.
    pub rtl: bool,
    /// Seconds each image stays up during a slideshow.
    pub slideshow_secs: f32,
    /// Fill the window's width and scroll, instead of fitting the whole image.
    pub fit_width: bool,
    /// Show the strip of thumbnails along the bottom.
    pub thumbnails: bool,
    pub sort: Sort,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            glass: cfg!(target_os = "macos"),
            transparency: 0.45,
            spread: true,
            rtl: false,
            slideshow_secs: 4.0,
            fit_width: false,
            thumbnails: false,
            sort: Sort::Name,
        }
    }
}

impl Settings {
    /// Read the saved settings; anything missing or unreadable keeps its default.
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Write the settings to disk. Failing to save is not worth interrupting
    /// the user for, so errors are ignored.
    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.serialize());
    }

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "glass" => settings.glass = value.parse().unwrap_or(settings.glass),
                "spread" => settings.spread = value.parse().unwrap_or(settings.spread),
                "rtl" => settings.rtl = value.parse().unwrap_or(settings.rtl),
                "fit_width" => settings.fit_width = value.parse().unwrap_or(settings.fit_width),
                "thumbnails" => {
                    settings.thumbnails = value.parse().unwrap_or(settings.thumbnails);
                }
                "sort" => {
                    let named = |sort: &Sort| sort.label().eq_ignore_ascii_case(value);
                    settings.sort = Sort::ALL.into_iter().find(named).unwrap_or(settings.sort);
                }
                "slideshow_secs" => {
                    if let Ok(v) = value.parse::<f32>()
                        && v.is_finite()
                    {
                        settings.slideshow_secs = v.clamp(1.0, 60.0);
                    }
                }
                "transparency" => {
                    if let Ok(v) = value.parse::<f32>()
                        && v.is_finite()
                    {
                        settings.transparency = v.clamp(0.0, 1.0);
                    }
                }
                _ => {}
            }
        }
        settings
    }

    fn serialize(&self) -> String {
        format!(
            "glass = {}\ntransparency = {}\nspread = {}\nrtl = {}\nslideshow_secs = {}\n\
             fit_width = {}\nthumbnails = {}\nsort = {}\n",
            self.glass,
            self.transparency,
            self.spread,
            self.rtl,
            self.slideshow_secs,
            self.fit_width,
            self.thumbnails,
            self.sort.label().to_lowercase()
        )
    }
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("settings.conf"))
}

/// The folder for the app's own files, following each platform's convention.
pub fn dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/Glance")
    } else if cfg!(windows) {
        var("APPDATA")?.join("Glance")
    } else {
        var("XDG_CONFIG_HOME")
            .or_else(|| Some(var("HOME")?.join(".config")))?
            .join("glance")
    };
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let settings = Settings {
            glass: false,
            transparency: 0.8,
            spread: false,
            rtl: true,
            slideshow_secs: 9.0,
            fit_width: true,
            thumbnails: true,
            sort: Sort::Size,
        };
        assert_eq!(Settings::parse(&settings.serialize()), settings);
    }

    #[test]
    fn bad_input_falls_back_to_defaults() {
        let parsed = Settings::parse("glass = maybe\ntransparency = 7\nnonsense\nspread=false");
        let defaults = Settings::default();
        assert_eq!(parsed.glass, defaults.glass);
        assert_eq!(parsed.transparency, 1.0); // out of range is clamped
        assert!(!parsed.spread);
    }
}
