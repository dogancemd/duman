//! Application-owned input types. The UI translates platform events into
//! these; the engine maps them onto Ghostty's encoder.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
}

/// Physical key identity (US-layout unshifted meaning for character keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// Unshifted character key: `a`-`z`, `0`-`9` or US punctuation.
    Char(char),
    Space,
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// Function key F1-F24.
    F(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInput {
    pub code: KeyCode,
    pub mods: Modifiers,
    /// Text the platform produced for this key, if any.
    pub text: Option<String>,
    pub repeat: bool,
}

impl KeyInput {
    pub fn new(code: KeyCode, mods: Modifiers) -> Self {
        Self {
            code,
            mods,
            text: None,
            repeat: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    /// Pointer moved; `held` is the button currently down, if any.
    Move {
        held: Option<MouseButton>,
    },
    /// Wheel notches; positive = away from the user (scroll up).
    Wheel(i32),
}

/// Geometry of the terminal surface in device pixels, as drawn by the UI.
/// The cell grid starts at (`padding_left`, `padding_top`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceGeometry {
    pub width: u32,
    pub height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding_left: u32,
    pub padding_top: u32,
}

impl SurfaceGeometry {
    /// Viewport cell under a surface position, clamped to the grid.
    pub fn cell_at(&self, x: f32, y: f32, cols: u16, rows: u16) -> (u16, u16) {
        let cw = self.cell_width.max(1) as f32;
        let ch = self.cell_height.max(1) as f32;
        let col = ((x - self.padding_left as f32) / cw).floor();
        let row = ((y - self.padding_top as f32) / ch).floor();
        let clamp = |v: f32, n: u16| v.clamp(0., f32::from(n.saturating_sub(1))) as u16;
        (clamp(col, cols), clamp(row, rows))
    }
}

/// A pointer event on the terminal surface. Positions are device pixels
/// relative to the surface's top-left corner (may lie outside it while a
/// button is held).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub x: f32,
    pub y: f32,
    pub mods: Modifiers,
    pub geometry: SurfaceGeometry,
    pub time: std::time::Instant,
}
