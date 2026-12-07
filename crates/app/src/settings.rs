//! User settings: an app-wide GPUI global, persisted as JSON in
//! `%APPDATA%\duman\settings.json`. Views observe the global and apply
//! changes live; a few settings (shell options) apply to new tabs only.

use std::path::PathBuf;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::appearance::Appearance;
use crate::keybindings::Keybindings;
use crate::profiles::{self, Profile, Shell};

pub const MIN_SCROLLBACK: usize = 1_000;
pub const MAX_SCROLLBACK: usize = 100_000;
pub const MIN_SIDEBAR_WIDTH: f32 = 120.;
pub const MAX_SIDEBAR_WIDTH: f32 = 600.;
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 210.;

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
    /// Id of the profile new tabs run; `None` = the first one.
    pub default_profile: Option<String>,
    /// The profiles; empty = the shells found on this PC (see
    /// [`Settings::profiles_mut`]).
    pub profiles: Vec<Profile>,
    /// Font, colors and wallpaper of every profile that does not change
    /// them. Kept at the top level of the file.
    #[serde(flatten)]
    pub appearance: Appearance,
    /// Warp-style command editor for PowerShell (new tabs).
    pub input_editor: bool,
    /// Lines of scrollback per tab (new tabs).
    pub scrollback_lines: usize,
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
            default_profile: None,
            profiles: Vec::new(),
            appearance: Appearance::default(),
            input_editor: true,
            scrollback_lines: 10_000,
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

    /// Clamp values a hand-edited file may have out of range, and give
    /// every profile a name and a unique id.
    pub fn sanitized(mut self) -> Self {
        self.appearance = self.appearance.sanitized();
        self.scrollback_lines = self.scrollback_lines.clamp(MIN_SCROLLBACK, MAX_SCROLLBACK);
        self.sidebar_width = clamp_sidebar_width(self.sidebar_width);
        self.default_profile = self
            .default_profile
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());
        self.profiles.retain(|p| {
            let ok =
                !matches!(&p.shell, Shell::Custom { command, .. } if command.trim().is_empty());
            if !ok {
                tracing::warn!(?p, "ignoring a custom profile without a command");
            }
            ok
        });
        let mut ids: Vec<String> = Vec::with_capacity(self.profiles.len());
        for p in &mut self.profiles {
            p.name = p.name.trim().to_owned();
            if p.name.is_empty() {
                p.name = "Profile".into();
            }
            let base = if p.id.trim().is_empty() {
                profiles::slug(&p.name)
            } else {
                p.id.trim().to_owned()
            };
            p.id = profiles::unique_id(&base, |id| ids.iter().any(|t| t == id));
            ids.push(p.id.clone());
            p.appearance = std::mem::take(&mut p.appearance).sanitized();
        }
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

    /// Every profile, in menu order.
    pub fn all_profiles(&self) -> &[Profile] {
        if self.profiles.is_empty() {
            profiles::detected()
        } else {
            &self.profiles
        }
    }

    /// The profiles, to edit. The first edit turns the found shells into
    /// the user's own list (and stops new ones being added by themselves).
    pub fn profiles_mut(&mut self) -> &mut Vec<Profile> {
        if self.profiles.is_empty() {
            self.profiles = profiles::detected().to_vec();
        }
        &mut self.profiles
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.all_profiles().iter().find(|p| p.id == id)
    }

    pub fn profile_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles_mut().iter_mut().find(|p| p.id == id)
    }

    /// The profile new tabs run.
    pub fn default_profile(&self) -> Profile {
        profiles::pick(self.all_profiles(), self.default_profile.as_deref())
            .cloned()
            .unwrap_or_else(|| Profile::new("cmd", "Command Prompt", Shell::Cmd))
    }

    /// How terminals of profile `id` look (the defaults for an unknown id).
    pub fn appearance_for(&self, id: &str) -> Appearance {
        match self.profile(id) {
            Some(p) => self.appearance.with(&p.appearance),
            None => self.appearance.clone(),
        }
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
    use crate::appearance::{AppearanceOverrides, MAX_BACKGROUND_BLUR, MAX_FONT_SIZE};
    use crate::palette::ColorPalette;

    #[test]
    fn missing_and_unknown_keys() {
        let s = Settings::parse(r#"{ "tab_layout": "vertical", "future_option": 1 }"#).unwrap();
        assert_eq!(s.tab_layout, TabLayout::Vertical);
        assert_eq!(s.appearance.font_size, 14.);
        assert_eq!(s.appearance.cursor_style, TextCursorStyle::Block);
        assert!(s.input_editor);
        let s = Settings::parse(r#"{ "cursor_style": "bar" }"#).unwrap();
        assert_eq!(s.appearance.cursor_style, TextCursorStyle::Bar);
        assert_eq!(s.appearance.cursor_style.toggled(), TextCursorStyle::Block);
    }

    #[test]
    fn appearance_keys_stay_at_the_top_level() {
        let s = Settings::parse(
            r#"{ "font_family": "Hack", "color_palette": "nord", "background_tint": 60 }"#,
        )
        .unwrap();
        assert_eq!(s.appearance.font_family.as_deref(), Some("Hack"));
        assert_eq!(s.appearance.color_palette, ColorPalette::Nord);
        assert_eq!(s.appearance.background_tint, 60);
        let json: serde_json::Value = serde_json::to_value(&s).unwrap();
        assert_eq!(json["font_family"], "Hack");
        assert!(json.get("appearance").is_none());
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let s =
            Settings::parse(r#"{ "font_size": 200, "scrollback_lines": 5, "font_family": "  " }"#)
                .unwrap();
        assert_eq!(s.appearance.font_size, MAX_FONT_SIZE);
        assert_eq!(s.scrollback_lines, MIN_SCROLLBACK);
        assert_eq!(s.appearance.font_family, None);

        let s = Settings::parse(
            r#"{ "background_tint": 250, "background_blur": 99, "background_image": "" }"#,
        )
        .unwrap();
        assert_eq!(s.appearance.background_tint, 100);
        assert_eq!(s.appearance.background_blur, MAX_BACKGROUND_BLUR);
        assert_eq!(s.appearance.background_image, None);

        let s = Settings::parse(r#"{ "sidebar_width": 9999 }"#).unwrap();
        assert_eq!(s.sidebar_width, MAX_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(10.), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(250.4), 250.);
    }

    #[test]
    fn profiles_get_names_and_unique_ids() {
        let s = Settings::parse(
            r#"{ "default_profile": " ", "profiles": [
                { "name": "My Shell", "shell": { "type": "cmd" } },
                { "name": "my shell", "shell": { "type": "cmd" } },
                { "id": "x", "name": " ", "shell": { "type": "powershell" } },
                { "name": "no command", "shell": { "type": "custom", "command": " " } } ] }"#,
        )
        .unwrap();
        assert_eq!(s.default_profile, None);
        let ids: Vec<_> = s.profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["my-shell", "my-shell-2", "x"]);
        assert_eq!(s.profiles[2].name, "Profile");
        assert_eq!(s.all_profiles().len(), 3);
    }

    #[test]
    fn found_shells_until_the_list_is_edited() {
        let mut s = Settings::default();
        assert!(s.profiles.is_empty());
        assert_eq!(s.all_profiles(), profiles::detected());
        let first = s.default_profile();
        assert_eq!(first.id, profiles::detected()[0].id);

        s.profile_mut(&first.id).unwrap().appearance.font_size = Some(20.);
        assert_eq!(s.profiles.len(), profiles::detected().len());
        assert_eq!(s.appearance_for(&first.id).font_size, 20.);
        assert_eq!(s.appearance_for("unknown").font_size, 14.);
    }

    #[test]
    fn round_trip() {
        let s = Settings {
            tab_layout: TabLayout::Vertical,
            sidebar_visible: false,
            sidebar_width: 300.,
            new_tab_directory: NewTabDirectory::Home,
            default_profile: Some("git-bash".into()),
            profiles: vec![Profile {
                directory: Some("~".into()),
                appearance: AppearanceOverrides {
                    color_palette: Some(ColorPalette::Dracula),
                    ..Default::default()
                },
                ..Profile::new(
                    "git-bash",
                    "Git Bash",
                    Shell::Custom {
                        command: r"C:\Program Files\Git\bin\bash.exe".into(),
                        args: vec!["-i".into(), "-l".into()],
                    },
                )
            }],
            appearance: Appearance {
                font_family: Some("Consolas".into()),
                font_size: 16.,
                cursor_style: TextCursorStyle::Bar,
                color_palette: ColorPalette::Nord,
                background_image: Some(PathBuf::from(r"C:\Pictures\wall.jpg")),
                background_tint: 70,
                background_blur: 8,
            },
            input_editor: false,
            scrollback_lines: 50_000,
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
