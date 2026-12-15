//! Colors for the window chrome (tab bar, sidebar, settings page). The
//! terminal itself uses the colors of its snapshot.

use gpui::{Hsla, rgb};

pub fn chrome_bg() -> Hsla {
    rgb(0x141414).into()
}
pub fn surface() -> Hsla {
    rgb(0x1c1c1c).into()
}
pub fn hover() -> Hsla {
    rgb(0x262626).into()
}
pub fn pressed() -> Hsla {
    rgb(0x333333).into()
}
pub fn border() -> Hsla {
    rgb(0x2a2a2a).into()
}
pub fn text() -> Hsla {
    rgb(0xe6e6e6).into()
}
pub fn text_muted() -> Hsla {
    rgb(0x8c8c8c).into()
}
pub fn accent() -> Hsla {
    rgb(0x4c8dff).into()
}
pub fn accent_text() -> Hsla {
    rgb(0xffffff).into()
}

/// Git file states in the status bar.
pub fn git_staged() -> Hsla {
    rgb(0x6cc070).into()
}
pub fn git_modified() -> Hsla {
    rgb(0xd7a94b).into()
}
pub fn git_conflicted() -> Hsla {
    rgb(0xe06c6c).into()
}

/// Family with the symbols used as icons (gear), present on all Windows
/// versions; the UI font may lack them.
pub const SYMBOL_FONT: &str = "Segoe UI Symbol";

/// Readable text over `bg`: the chrome's light text, or dark text over
/// light terminal palettes.
pub fn text_on(bg: Hsla) -> Hsla {
    if bg.l > 0.6 {
        rgb(0x1c1c1c).into()
    } else {
        text()
    }
}
