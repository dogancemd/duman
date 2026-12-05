//! Rust-owned render snapshots. Nothing here borrows FFI memory.

/// Grid size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
}

impl GridSize {
    pub const MIN: GridSize = GridSize { cols: 2, rows: 1 };

    pub fn clamped(self) -> Self {
        Self {
            cols: self.cols.max(Self::MIN.cols),
            rows: self.rows.max(Self::MIN.rows),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

impl From<libghostty_vt::color::Rgb> for Rgb {
    fn from(c: libghostty_vt::color::Rgb) -> Self {
        Self::new(c.r, c.g, c.b)
    }
}

impl From<Rgb> for libghostty_vt::color::Rgb {
    fn from(c: Rgb) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

/// Default colors for a terminal: what unstyled text, the background and
/// the cursor use, and the 16 ANSI colors (palette indices 0-15). Programs
/// can still override them at run time (OSC 4/10/11/12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorScheme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub ansi: [Rgb; 16],
}

impl ColorScheme {
    /// The colors an engine has when no scheme is set.
    pub fn ghostty_default() -> Self {
        let palette = libghostty_vt::color::Palette::default();
        let white = Rgb::new(0xff, 0xff, 0xff);
        Self {
            foreground: white,
            background: Rgb::new(0, 0, 0),
            cursor: white,
            ansi: std::array::from_fn(|i| palette.0[i].into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UnderlineKind {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: UnderlineKind,
    /// `None` draws the underline in the text color (SGR 58 sets it).
    pub underline_color: Option<Rgb>,
    pub strikethrough: bool,
    pub invisible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum CellWidth {
    #[default]
    Single,
    /// First column of a two-column character.
    WideLeading,
    /// Second column of a wide character; never draws a glyph.
    WideContinuation,
}

/// One grid cell. Colors are fully resolved: palette, defaults, inverse
/// video and selection have already been applied.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Cell {
    /// Grapheme cluster (may be empty, may contain combining marks).
    pub text: String,
    pub foreground: Rgb,
    /// `None` means the terminal default background (not painted per cell).
    pub background: Option<Rgb>,
    pub style: CellStyle,
    pub width: CellWidth,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RenderLine {
    pub cells: Vec<Cell>,
    pub wrapped: bool,
}

impl RenderLine {
    /// Plain text of the line with trailing blanks trimmed. Wide
    /// continuation cells contribute nothing; blank cells become spaces.
    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.cells.len());
        for c in &self.cells {
            match c.width {
                CellWidth::WideContinuation => {}
                _ if c.text.is_empty() => s.push(' '),
                _ => s.push_str(&c.text),
            }
        }
        s.truncate(s.trim_end().len());
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub blinking: bool,
    pub color: Option<Rgb>,
    /// Cursor sits on the right half of a wide character.
    pub at_wide_tail: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ViewportState {
    /// Rows of history above the active area.
    pub scrollback_rows: usize,
    /// Whether the viewport is pinned to the active area (not scrolled back).
    pub at_bottom: bool,
    pub scrollbar: ScrollbarState,
}

/// Scroll position in rows, for drawing a scrollbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ScrollbarState {
    /// Rows in scrollback plus the active area.
    pub total: u64,
    /// First visible row (0 = top of scrollback).
    pub offset: u64,
    /// Visible rows.
    pub len: u64,
}

impl ScrollbarState {
    /// There is history to scroll through.
    pub fn scrollable(&self) -> bool {
        self.total > self.len && self.len > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderSnapshot {
    pub size: GridSize,
    pub lines: Vec<RenderLine>,
    /// `None` when hidden or outside the viewport.
    pub cursor: Option<Cursor>,
    pub default_foreground: Rgb,
    pub default_background: Rgb,
    /// The 16 ANSI colors in effect (palette indices 0-15).
    pub ansi: [Rgb; 16],
    /// Monotonic per session; increases with each snapshot.
    pub generation: u64,
    /// Echoes the layout epoch of the last resize the engine applied, so the
    /// UI can avoid drawing stale geometry.
    pub layout_epoch: u64,
    pub viewport: ViewportState,
    /// Terminal modes the UI needs for input decisions.
    pub modes: InputModes,
}

/// Modes and state that change how the UI routes input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputModes {
    /// A text selection exists (right-click copies instead of pasting).
    pub has_selection: bool,
    /// The application requested mouse reporting (Shift overrides it).
    pub mouse_tracking: bool,
    /// Bracketed paste is on, so multiline pastes are not executed blindly.
    pub bracketed_paste: bool,
    /// The integrated shell waits at an empty prompt: the app's input
    /// editor owns keyboard input and is drawn at the cursor.
    pub shell_prompt: bool,
}

impl RenderSnapshot {
    /// All visible lines as text (for tests and diagnostics).
    pub fn text_lines(&self) -> Vec<String> {
        self.lines.iter().map(RenderLine::text).collect()
    }

    pub fn contains_text(&self, needle: &str) -> bool {
        self.lines.iter().any(|l| l.text().contains(needle))
    }
}
