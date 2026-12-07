//! How a terminal looks: font, cursor, colors and wallpaper. The settings
//! hold one full [`Appearance`] (the defaults, stored at the top level of
//! the file as before), and each profile may override any part of it with
//! [`AppearanceOverrides`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::palette::ColorPalette;
use crate::settings::TextCursorStyle;

pub const MIN_FONT_SIZE: f32 = 8.;
pub const MAX_FONT_SIZE: f32 = 32.;
pub const DEFAULT_FONT_SIZE: f32 = 14.;
pub const DEFAULT_BACKGROUND_TINT: u8 = 85;
pub const MAX_BACKGROUND_BLUR: u8 = 40;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// `None` picks the first installed of Cascadia Mono, Consolas, ...
    pub font_family: Option<String>,
    pub font_size: f32,
    /// Programs (e.g. editors) can still pick their own.
    pub cursor_style: TextCursorStyle,
    /// Programs can still override single colors.
    pub color_palette: ColorPalette,
    /// Picture shown behind the terminal text.
    pub background_image: Option<PathBuf>,
    /// Opacity, in percent, of the palette background drawn over the image.
    pub background_tint: u8,
    /// Gaussian blur radius of the image, in pixels.
    pub background_blur: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size: DEFAULT_FONT_SIZE,
            cursor_style: TextCursorStyle::default(),
            color_palette: ColorPalette::default(),
            background_image: None,
            background_tint: DEFAULT_BACKGROUND_TINT,
            background_blur: 0,
        }
    }
}

/// A profile's own background: none even if the defaults have one, or a
/// picture of its own. Stored as `"none"` or `{ "image": "C:\\..." }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundImage {
    None,
    Image(PathBuf),
}

/// What a profile changes; `None` keeps the default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_style: Option<TextCursorStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_palette: Option<ColorPalette>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_image: Option<BackgroundImage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_tint: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_blur: Option<u8>,
}

impl Appearance {
    /// These defaults with `o` applied.
    pub fn with(&self, o: &AppearanceOverrides) -> Self {
        Self {
            font_family: o.font_family.clone().or_else(|| self.font_family.clone()),
            font_size: o.font_size.unwrap_or(self.font_size),
            cursor_style: o.cursor_style.unwrap_or(self.cursor_style),
            color_palette: o.color_palette.unwrap_or(self.color_palette),
            background_image: match &o.background_image {
                Some(BackgroundImage::None) => None,
                Some(BackgroundImage::Image(p)) => Some(p.clone()),
                None => self.background_image.clone(),
            },
            background_tint: o.background_tint.unwrap_or(self.background_tint),
            background_blur: o.background_blur.unwrap_or(self.background_blur),
        }
    }

    /// Every value set, so that editing the defaults and editing a
    /// profile can share one code path (see [`Appearance::from_overrides`]).
    pub fn as_overrides(&self) -> AppearanceOverrides {
        AppearanceOverrides {
            font_family: self.font_family.clone(),
            font_size: Some(self.font_size),
            cursor_style: Some(self.cursor_style),
            color_palette: Some(self.color_palette),
            background_image: Some(match &self.background_image {
                Some(p) => BackgroundImage::Image(p.clone()),
                None => BackgroundImage::None,
            }),
            background_tint: Some(self.background_tint),
            background_blur: Some(self.background_blur),
        }
    }

    /// The built-in defaults with `o` applied: a cleared value goes back to
    /// the built-in one.
    pub fn from_overrides(o: &AppearanceOverrides) -> Self {
        Self::default().with(o)
    }

    /// The picture and blur to load, if any.
    pub fn wallpaper(&self) -> Option<(PathBuf, u8)> {
        self.background_image
            .clone()
            .map(|p| (p, self.background_blur))
    }

    /// Clamp values a hand-edited file may have out of range.
    pub fn sanitized(mut self) -> Self {
        self.font_size = clamp_font_size(self.font_size).unwrap_or(DEFAULT_FONT_SIZE);
        self.font_family = clean_font(self.font_family);
        self.background_image = self.background_image.filter(|p| !p.as_os_str().is_empty());
        self.background_tint = self.background_tint.min(100);
        self.background_blur = self.background_blur.min(MAX_BACKGROUND_BLUR);
        self
    }
}

impl AppearanceOverrides {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn sanitized(mut self) -> Self {
        self.font_size = self.font_size.and_then(clamp_font_size);
        self.font_family = clean_font(self.font_family);
        if let Some(BackgroundImage::Image(p)) = &self.background_image
            && p.as_os_str().is_empty()
        {
            self.background_image = None;
        }
        self.background_tint = self.background_tint.map(|t| t.min(100));
        self.background_blur = self.background_blur.map(|b| b.min(MAX_BACKGROUND_BLUR));
        self
    }
}

fn clamp_font_size(size: f32) -> Option<f32> {
    size.is_finite()
        .then(|| size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE))
}

fn clean_font(font: Option<String>) -> Option<String> {
    font.map(|f| f.trim().to_owned()).filter(|f| !f.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_apply_on_top_of_the_defaults() {
        let defaults = Appearance {
            font_family: Some("Consolas".into()),
            background_image: Some(PathBuf::from(r"C:\wall.jpg")),
            ..Appearance::default()
        };
        assert_eq!(defaults.with(&AppearanceOverrides::default()), defaults);

        let o = AppearanceOverrides {
            font_size: Some(18.),
            color_palette: Some(ColorPalette::Nord),
            background_image: Some(BackgroundImage::None),
            ..Default::default()
        };
        let a = defaults.with(&o);
        assert_eq!(a.font_family.as_deref(), Some("Consolas"));
        assert_eq!(a.font_size, 18.);
        assert_eq!(a.color_palette, ColorPalette::Nord);
        assert_eq!(a.background_image, None);
        assert_eq!(a.wallpaper(), None);

        let o = AppearanceOverrides {
            background_image: Some(BackgroundImage::Image(r"C:\other.png".into())),
            background_blur: Some(5),
            ..Default::default()
        };
        assert_eq!(
            defaults.with(&o).wallpaper(),
            Some((PathBuf::from(r"C:\other.png"), 5))
        );
    }

    #[test]
    fn defaults_survive_a_round_trip_through_overrides() {
        let a = Appearance {
            font_family: Some("Hack".into()),
            font_size: 12.,
            cursor_style: TextCursorStyle::Bar,
            color_palette: ColorPalette::Dracula,
            background_image: Some(r"C:\x.png".into()),
            background_tint: 40,
            background_blur: 3,
        };
        assert_eq!(Appearance::from_overrides(&a.as_overrides()), a);
        // Clearing a value restores the built-in default.
        let mut o = a.as_overrides();
        o.font_size = None;
        o.font_family = None;
        let b = Appearance::from_overrides(&o);
        assert_eq!(b.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(b.font_family, None);
    }

    #[test]
    fn serde_shape() {
        let o: AppearanceOverrides = serde_json::from_str(
            r#"{ "font_size": 99, "background_image": "none", "background_tint": 200 }"#,
        )
        .unwrap();
        let o = o.sanitized();
        assert_eq!(o.font_size, Some(MAX_FONT_SIZE));
        assert_eq!(o.background_image, Some(BackgroundImage::None));
        assert_eq!(o.background_tint, Some(100));

        let o = AppearanceOverrides {
            background_image: Some(BackgroundImage::Image(r"C:\a.png".into())),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&o).unwrap(),
            r#"{"background_image":{"image":"C:\\a.png"}}"#
        );
        assert_eq!(
            serde_json::to_string(&AppearanceOverrides::default()).unwrap(),
            "{}"
        );
    }
}
