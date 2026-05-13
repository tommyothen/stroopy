use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Full theme definition — loaded from a TOML file and hot-reloaded
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub name: String,
    pub colors: ThemeColors,
    pub font: ThemeFont,
    pub overlay: ThemeOverlay,
}

impl Default for Theme {
    fn default() -> Self {
        murmur()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeColors {
    /// Primary accent (pulse glow, waveform fill)
    pub accent: String,
    /// Background of the overlay panel
    pub background: String,
    /// Text color (bar style transcription preview)
    pub text: String,
    /// Muted / inactive color
    pub muted: String,
    /// Error / failed state
    pub error: String,
    /// Success / done state
    pub success: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeFont {
    pub family: String,
    pub size: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeOverlay {
    pub border_radius: f32,
    pub padding: f32,
    pub blur: bool,
    /// Optional glow/shadow intensity (0.0 = none)
    pub glow: f32,
    /// Number of spectrum bars to render
    #[serde(default = "default_bar_count")]
    pub bar_count: u32,
    /// Spacing between bars in pixels
    #[serde(default = "default_bar_spacing")]
    pub bar_spacing: f32,
    /// Bar corner radius
    #[serde(default = "default_bar_radius")]
    pub bar_radius: f32,
    /// Minimum bar height (so they're visible at silence)
    #[serde(default = "default_bar_min_height")]
    pub bar_min_height: f32,
}

fn default_bar_count() -> u32 {
    32
}
fn default_bar_spacing() -> f32 {
    3.0
}
fn default_bar_radius() -> f32 {
    2.0
}
fn default_bar_min_height() -> f32 {
    3.0
}

// ── Shipped presets ──────────────────────────────────────────────────────────

pub fn catppuccin_mocha() -> Theme {
    Theme {
        name: "Catppuccin Mocha".into(),
        colors: ThemeColors {
            accent: "#cba6f7".into(),     // mauve
            background: "#1e1e2e".into(), // base
            text: "#cdd6f4".into(),       // text
            muted: "#585b70".into(),      // surface2
            error: "#f38ba8".into(),      // red
            success: "#a6e3a1".into(),    // green
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 12.0,
            padding: 16.0,
            blur: true,
            glow: 0.4,
            bar_count: 32,
            bar_spacing: 3.0,
            bar_radius: 2.0,
            bar_min_height: 3.0,
        },
    }
}

pub fn tokyo_night() -> Theme {
    Theme {
        name: "Tokyo Night".into(),
        colors: ThemeColors {
            accent: "#7aa2f7".into(),
            background: "#1a1b26".into(),
            text: "#c0caf5".into(),
            muted: "#565f89".into(),
            error: "#f7768e".into(),
            success: "#9ece6a".into(),
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 10.0,
            padding: 14.0,
            blur: true,
            glow: 0.3,
            bar_count: 32,
            bar_spacing: 3.0,
            bar_radius: 2.0,
            bar_min_height: 3.0,
        },
    }
}

pub fn gruvbox_dark() -> Theme {
    Theme {
        name: "Gruvbox Dark".into(),
        colors: ThemeColors {
            accent: "#d3869b".into(),
            background: "#282828".into(),
            text: "#ebdbb2".into(),
            muted: "#504945".into(),
            error: "#fb4934".into(),
            success: "#b8bb26".into(),
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 4.0,
            padding: 12.0,
            blur: false,
            glow: 0.0,
            bar_count: 32,
            bar_spacing: 3.0,
            bar_radius: 0.0,
            bar_min_height: 3.0,
        },
    }
}

pub fn nord() -> Theme {
    Theme {
        name: "Nord".into(),
        colors: ThemeColors {
            accent: "#88c0d0".into(),
            background: "#2e3440".into(),
            text: "#eceff4".into(),
            muted: "#4c566a".into(),
            error: "#bf616a".into(),
            success: "#a3be8c".into(),
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 8.0,
            padding: 14.0,
            blur: true,
            glow: 0.2,
            bar_count: 32,
            bar_spacing: 3.0,
            bar_radius: 2.0,
            bar_min_height: 3.0,
        },
    }
}

pub fn murmur() -> Theme {
    Theme {
        name: "Murmur".into(),
        colors: ThemeColors {
            accent: "#8DDEFC".into(),     // hyprland active border
            background: "#0E1014".into(), // hyprland shadow
            text: "#B5BBD9".into(),       // waybar text
            muted: "#565967".into(),      // waybar muted
            error: "#E27878".into(),
            success: "#A4D67E".into(),
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 28.0,
            padding: 12.0,
            blur: true,
            glow: 0.7,
            bar_count: 16,
            bar_spacing: 2.5,
            bar_radius: 1.5,
            bar_min_height: 2.0,
        },
    }
}

pub fn rose_pine() -> Theme {
    Theme {
        name: "Rosé Pine".into(),
        colors: ThemeColors {
            accent: "#c4a7e7".into(),
            background: "#191724".into(),
            text: "#e0def4".into(),
            muted: "#6e6a86".into(),
            error: "#eb6f92".into(),
            success: "#31748f".into(),
        },
        font: ThemeFont {
            family: "JetBrainsMono Nerd Font".into(),
            size: 13.0,
        },
        overlay: ThemeOverlay {
            border_radius: 12.0,
            padding: 16.0,
            blur: true,
            glow: 0.35,
            bar_count: 32,
            bar_spacing: 3.0,
            bar_radius: 2.0,
            bar_min_height: 3.0,
        },
    }
}

/// Resolve a theme by name key or fall back to Murmur (the default)
pub fn by_name(name: &str) -> Theme {
    match name {
        "murmur" | "default" => murmur(),
        "catppuccin-mocha" | "catppuccin" => catppuccin_mocha(),
        "tokyo-night" | "tokyonight" => tokyo_night(),
        "gruvbox" | "gruvbox-dark" => gruvbox_dark(),
        "nord" => nord(),
        "rose-pine" | "rosepine" => rose_pine(),
        _ => murmur(),
    }
}

/// Resolve a theme by preset key, direct TOML path, or
/// `$XDG_CONFIG_HOME/murmur/themes/<name>.toml`.
pub fn load(name_or_path: &str) -> Theme {
    if let Some(theme) = load_from_explicit_path(name_or_path) {
        return theme;
    }

    if let Some(theme) = load_from_config_theme_dir(name_or_path) {
        return theme;
    }

    by_name(name_or_path)
}

fn load_from_explicit_path(name_or_path: &str) -> Option<Theme> {
    let path = Path::new(name_or_path);
    if path.components().next().is_none() || !path.exists() {
        return None;
    }
    load_from_path(path)
}

fn load_from_config_theme_dir(name: &str) -> Option<Theme> {
    if name.contains(std::path::MAIN_SEPARATOR) || name.ends_with(".toml") {
        return None;
    }

    let path: PathBuf = crate::config::config_dir()
        .join("themes")
        .join(format!("{name}.toml"));
    load_from_path(&path)
}

fn load_from_path(path: &Path) -> Option<Theme> {
    let raw = std::fs::read_to_string(path).ok()?;
    toml::from_str::<Theme>(&raw).ok()
}
