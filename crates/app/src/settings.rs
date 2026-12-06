//! User settings: an app-wide GPUI global, persisted as JSON in
//! `%APPDATA%\duman\settings.json`. Views observe the global and apply
//! changes live; a few settings (shell options) apply to new tabs only.

use std::path::PathBuf;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::keybindings::Keybindings;
use crate::palette::ColorPalette;

pub const MIN_FONT_SIZE: f32 = 8.;
pub const MAX_FONT_SIZE: f32 = 32.;
pub const MIN_SCROLLBACK: usize = 1_000;
pub const MAX_SCROLLBACK: usize = 100_000;
pub const MIN_SIDEBAR_WIDTH: f32 = 120.;
pub const MAX_SIDEBAR_WIDTH: f32 = 600.;
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 210.;
pub const DEFAULT_BACKGROUND_TINT: u8 = 85;
pub const MAX_BACKGROUND_BLUR: u8 = 40;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabLayout {
    /// A strip of tabs above the terminal.
    #[default]
    Horizontal,
    /// A list of tabs in a sidebar on the left.
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewTabDirectory {
    /// The directory of the tab the new one is opened from.
    #[default]
    Current,
    /// The user's home directory.
    Home,
}

/// The cursor's shape until a program asks for another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextCursorStyle {
    /// A filled cell.
    #[default]
    Block,
    /// A thin vertical line before the cell.
    Bar,
}

impl TextCursorStyle {
    pub fn toggled(self) -> Self {
        match self {
            Self::Block => Self::Bar,
            Self::Bar => Self::Block,
        }
    }

    pub fn shape(self) -> terminal_core::CursorShape {
        match self {
            Self::Block => terminal_core::CursorShape::Block,
            Self::Bar => terminal_core::CursorShape::Bar,
        }
    }
}

/// Unknown keys are ignored and missing ones take their defaults, so the
/// file stays readable across versions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub tab_layout: TabLayout,
    /// Vertical layout: the tab sidebar is shown (a shortcut toggles it).
    pub sidebar_visible: bool,
    /// Vertical layout: sidebar width in logical pixels (drag its edge).
    pub sidebar_width: f32,
    pub new_tab_directory: NewTabDirectory,
    /// `None` picks the first installed of Cascadia Mono, Consolas, ...
    pub font_family: Option<String>,
    pub font_size: f32,
    /// Applies live; programs (e.g. editors) can still pick their own.
    pub cursor_style: TextCursorStyle,
    /// Warp-style command editor for PowerShell (new tabs).
    pub input_editor: bool,
    /// Lines of scrollback per tab (new tabs).
    pub scrollback_lines: usize,
    /// Terminal colors (applies live; programs can still override them).
    pub color_palette: ColorPalette,
    /// Picture shown behind the terminal text.
    pub background_image: Option<PathBuf>,
    /// Opacity, in percent, of the palette background drawn over the image.
    pub background_tint: u8,
    /// Gaussian blur radius of the image, in pixels.
    pub background_blur: u8,
    /// Shortcuts changed from their defaults.
    pub keybindings: Keybindings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tab_layout: TabLayout::default(),
            sidebar_visible: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            new_tab_directory: NewTabDirectory::default(),
            font_family: None,
            font_size: 14.,
            cursor_style: TextCursorStyle::default(),
            input_editor: true,
            scrollback_lines: 10_000,
            color_palette: ColorPalette::default(),
            background_image: None,
            background_tint: DEFAULT_BACKGROUND_TINT,
            background_blur: 0,
            keybindings: Keybindings::default(),
        }
    }
}

impl Global for Settings {}

pub fn clamp_sidebar_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH).round()
    } else {
        DEFAULT_SIDEBAR_WIDTH
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(base).join("duman").join("settings.json"))
    }

    /// Where settings lived before the app was named duman. Read only when
    /// the new file does not exist yet; the next save writes the new path.
    fn legacy_path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(base).join("terminal").join("settings.json"))
    }

    /// Settings from disk; defaults when the file is missing or invalid.
    pub fn load() -> Self {
        let Some(mut path) = Self::path() else {
            return Self::default();
        };
        if !path.exists()
            && let Some(old) = Self::legacy_path().filter(|p| p.exists())
        {
            path = old;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), "invalid settings file, using defaults: {e}");
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                tracing::warn!(path = %path.display(), "cannot read settings: {e}");
                Self::default()
            }
        }
    }

    pub fn parse(text: &str) -> serde_json::Result<Self> {
        serde_json::from_str::<Self>(text).map(Self::sanitized)
    }

    /// Clamp values a hand-edited file may have out of range.
    pub fn sanitized(mut self) -> Self {
        self.font_size = if self.font_size.is_finite() {
            self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            Self::default().font_size
        };
        self.scrollback_lines = self.scrollback_lines.clamp(MIN_SCROLLBACK, MAX_SCROLLBACK);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self.font_family = self
            .font_family
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty());
        self.background_image = self.background_image.filter(|p| !p.as_os_str().is_empty());
        self.background_tint = self.background_tint.min(100);
        self.background_blur = self.background_blur.min(MAX_BACKGROUND_BLUR);
        self
    }

    /// Write atomically (temp file + rename) so a crash cannot leave a
    /// half-written file.
    pub fn save(&self) -> anyhow::Result<PathBuf> {
        let path = Self::path().ok_or_else(|| anyhow::anyhow!("APPDATA is not set"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)? + "\n")?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Change the settings, notify observers and save.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self)) {
        let mut next = Self::get(cx).clone();
        f(&mut next);
        let next = next.sanitized();
        if &next == Self::get(cx) {
            return;
        }
        if let Err(e) = next.save() {
            tracing::warn!("cannot save settings: {e:#}");
        }
        cx.set_global(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_unknown_keys() {
        let s = Settings::parse(r#"{ "tab_layout": "vertical", "future_option": 1 }"#).unwrap();
        assert_eq!(s.tab_layout, TabLayout::Vertical);
        assert_eq!(s.font_size, 14.);
        assert_eq!(s.cursor_style, TextCursorStyle::Block);
        assert!(s.input_editor);
        let s = Settings::parse(r#"{ "cursor_style": "bar" }"#).unwrap();
        assert_eq!(s.cursor_style, TextCursorStyle::Bar);
        assert_eq!(s.cursor_style.toggled(), TextCursorStyle::Block);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let s =
            Settings::parse(r#"{ "font_size": 200, "scrollback_lines": 5, "font_family": "  " }"#)
                .unwrap();
        assert_eq!(s.font_size, MAX_FONT_SIZE);
        assert_eq!(s.scrollback_lines, MIN_SCROLLBACK);
        assert_eq!(s.font_family, None);

        let s = Settings::parse(
            r#"{ "background_tint": 250, "background_blur": 99, "background_image": "" }"#,
        )
        .unwrap();
        assert_eq!(s.background_tint, 100);
        assert_eq!(s.background_blur, MAX_BACKGROUND_BLUR);
        assert_eq!(s.background_image, None);

        let s = Settings::parse(r#"{ "sidebar_width": 9999 }"#).unwrap();
        assert_eq!(s.sidebar_width, MAX_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(10.), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(250.4), 250.);
    }

    #[test]
    fn round_trip() {
        let s = Settings {
            tab_layout: TabLayout::Vertical,
            sidebar_visible: false,
            sidebar_width: 300.,
            new_tab_directory: NewTabDirectory::Home,
            font_family: Some("Consolas".into()),
            font_size: 16.,
            cursor_style: TextCursorStyle::Bar,
            input_editor: false,
            scrollback_lines: 50_000,
            color_palette: ColorPalette::Nord,
            background_image: Some(PathBuf::from(r"C:\Pictures\wall.jpg")),
            background_tint: 70,
            background_blur: 8,
            keybindings: {
                use crate::keybindings::{Action, KeyChord};
                let mut k = Keybindings::default();
                k.add(Action::NewTab, KeyChord::parse("ctrl+alt+n").unwrap());
                k.set(Action::Copy, vec![]);
                k
            },
        };
        let text = serde_json::to_string_pretty(&s).unwrap();
        assert_eq!(Settings::parse(&text).unwrap(), s);
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(Settings::parse("{ nope").is_err());
        assert!(Settings::parse(r#"{ "tab_layout": "diagonal" }"#).is_err());
    }
}
