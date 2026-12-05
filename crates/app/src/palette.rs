//! Built-in terminal color palettes offered on the settings page.

use serde::{Deserialize, Serialize};
use terminal_core::{ColorScheme, Rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPalette {
    /// Ghostty's built-in colors.
    #[default]
    Default,
    TokyoNight,
    Dracula,
    Catppuccin,
    Nord,
    Gruvbox,
    Monokai,
    SolarizedDark,
    SolarizedLight,
    OneLight,
}

impl ColorPalette {
    pub const ALL: [Self; 10] = [
        Self::Default,
        Self::TokyoNight,
        Self::Dracula,
        Self::Catppuccin,
        Self::Nord,
        Self::Gruvbox,
        Self::Monokai,
        Self::SolarizedDark,
        Self::SolarizedLight,
        Self::OneLight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default Dark",
            Self::TokyoNight => "Tokyo Night",
            Self::Dracula => "Dracula",
            Self::Catppuccin => "Catppuccin",
            Self::Nord => "Nord",
            Self::Gruvbox => "Gruvbox",
            Self::Monokai => "Monokai",
            Self::SolarizedDark => "Solarized Dark",
            Self::SolarizedLight => "Solarized Light",
            Self::OneLight => "One Light",
        }
    }

    /// What to give the engine: `None` keeps Ghostty's own colors.
    pub fn scheme(self) -> Option<ColorScheme> {
        let (fg, bg, cursor, ansi) = match self {
            Self::Default => return None,
            Self::TokyoNight => (
                0xc0caf5,
                0x1a1b26,
                0xc0caf5,
                [
                    0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                    0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
                ],
            ),
            Self::Dracula => (
                0xf8f8f2,
                0x282a36,
                0xf8f8f2,
                [
                    0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                    0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
                ],
            ),
            // Mocha flavor.
            Self::Catppuccin => (
                0xcdd6f4,
                0x1e1e2e,
                0xf5e0dc,
                [
                    0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                    0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
                ],
            ),
            Self::Nord => (
                0xd8dee9,
                0x2e3440,
                0xd8dee9,
                [
                    0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                    0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
                ],
            ),
            // Dark, medium contrast.
            Self::Gruvbox => (
                0xebdbb2,
                0x282828,
                0xebdbb2,
                [
                    0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                    0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
                ],
            ),
            Self::Monokai => (
                0xf8f8f2,
                0x272822,
                0xf8f8f0,
                [
                    0x272822, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf8f8f2,
                    0x75715e, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf9f8f5,
                ],
            ),
            Self::SolarizedDark => (0x839496, 0x002b36, 0x93a1a1, SOLARIZED),
            Self::SolarizedLight => (0x657b83, 0xfdf6e3, 0x586e75, SOLARIZED),
            Self::OneLight => (
                0x383a42,
                0xfafafa,
                0x526fff,
                [
                    0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x0184bc, 0xa626a4, 0x0997b3, 0xfafafa,
                    0x4f525e, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
                ],
            ),
        };
        Some(ColorScheme {
            foreground: hex(fg),
            background: hex(bg),
            cursor: hex(cursor),
            ansi: ansi.map(hex),
        })
    }

    /// The colors this palette shows (for previews).
    pub fn colors(self) -> ColorScheme {
        self.scheme().unwrap_or_else(ColorScheme::ghostty_default)
    }
}

const SOLARIZED: [u32; 16] = [
    0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x002b36,
    0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
];

fn hex(v: u32) -> Rgb {
    let [_, r, g, b] = v.to_be_bytes();
    Rgb::new(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_palette_has_colors() {
        for p in ColorPalette::ALL {
            assert_eq!(p.scheme().is_none(), p == ColorPalette::Default);
            let c = p.colors();
            assert_ne!(c.foreground, c.background, "{}", p.name());
        }
        assert_eq!(hex(0x1a1b26), Rgb::new(0x1a, 0x1b, 0x26));
    }

    #[test]
    fn serde_names() {
        let json = serde_json::to_string(&ColorPalette::SolarizedLight).unwrap();
        assert_eq!(json, r#""solarized_light""#);
        let p: ColorPalette = serde_json::from_str(r#""tokyo_night""#).unwrap();
        assert_eq!(p, ColorPalette::TokyoNight);
    }
}
