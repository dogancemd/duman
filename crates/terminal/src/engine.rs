//! Safe adapter over `libghostty-vt`.
//!
//! The [`Engine`] owns the Ghostty terminal and all helper objects. It is
//! deliberately `!Send`: create, use and drop it on one thread (the session
//! worker). Everything it hands out is Rust-owned.

use std::time::{Duration, Instant};

use libghostty_vt::{
    Terminal,
    color::Palette,
    effect,
    fmt::{Format, Formatter},
    focus,
    key::{self, Key},
    mode::Mode,
    mouse,
    point::{Coordinate, Point},
    render::{CellIterator, RenderState, RowIterator},
    report::SizeReportSize,
    screen::{CellWide, Screen},
    selection::gesture::{
        self, Autoscroll, AutoscrollTickEvent, DragEvent, Gesture, PressEvent, ReleaseEvent,
    },
    style::{StyleColor, Underline},
    terminal::{CursorStyle, ScrollViewport},
};

use crate::input::{
    KeyCode, KeyInput, Modifiers, MouseButton, MouseInput, MouseKind, SurfaceGeometry,
};
use crate::snapshot::{
    Cell, CellStyle, CellWidth, ColorScheme, Cursor, CursorShape, GridSize, InputModes, RenderLine,
    RenderSnapshot, Rgb, ScrollbarState, UnderlineKind, ViewportState,
};

/// Maximum interval between clicks of a double/triple click (Windows default).
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
/// How often the worker should call [`Engine::autoscroll_tick`] while a
/// selection drag is past the top or bottom edge.
pub const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(20);

/// Result of a pointer event.
#[derive(Debug, Default)]
pub struct MouseOutcome {
    /// Bytes for the PTY (mouse reports, alternate-scroll arrow keys).
    pub pty: Vec<u8>,
    /// Selection or viewport changed; publish a new snapshot.
    pub redraw: bool,
}

#[derive(Clone, Copy, Debug)]
struct CellInfo {
    text: bool,
    /// Wide-character spacer: not a character of its own.
    spacer: bool,
    faint: bool,
    /// The row soft-wraps into the next one.
    wrapped: bool,
}

#[derive(Clone, Copy, Debug)]
struct AutoscrollState {
    x: f32,
    y: f32,
    geometry: SurfaceGeometry,
    rectangle: bool,
}

/// Selection-gesture and mouse-report state, kept next to the terminal.
struct Pointer {
    gesture: Gesture<'static>,
    press: PressEvent<'static>,
    drag: DragEvent<'static>,
    release: ReleaseEvent<'static>,
    tick: AutoscrollTickEvent<'static>,
    encoder: mouse::Encoder<'static>,
    event: mouse::Event<'static>,
    /// A left-button selection gesture is in progress.
    selecting: bool,
    autoscroll: Option<AutoscrollState>,
    /// Bitmask of buttons currently held (for motion reports).
    held: u8,
    epoch: Instant,
}

impl Pointer {
    fn new() -> Result<Self> {
        let mut press = PressEvent::new()?;
        press.set_repeat_interval(MULTI_CLICK_INTERVAL)?;
        let mut encoder = mouse::Encoder::new()?;
        encoder.set_track_last_cell(true);
        Ok(Self {
            gesture: Gesture::new()?,
            press,
            drag: DragEvent::new()?,
            release: ReleaseEvent::new()?,
            tick: AutoscrollTickEvent::new()?,
            encoder,
            event: mouse::Event::new()?,
            selecting: false,
            autoscroll: None,
            held: 0,
            epoch: Instant::now(),
        })
    }
}

fn button_bit(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
    }
}

fn ghostty_button(b: MouseButton) -> mouse::Button {
    match b {
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Middle => mouse::Button::Middle,
        MouseButton::Right => mouse::Button::Right,
    }
}

fn gesture_geometry(g: &SurfaceGeometry, cols: u16) -> gesture::Geometry {
    gesture::Geometry {
        columns: u32::from(cols).max(1),
        cell_width: g.cell_width.max(1),
        padding_left: g.padding_left,
        screen_height: g.height.max(1),
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("libghostty-vt: {0}")]
    Ghostty(#[from] libghostty_vt::Error),
}

/// Side effects requested by the terminal stream, drained after each write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    TitleChanged(String),
    /// Raw shell-reported directory (OSC 7 etc). May be a URI or a path on a
    /// remote / WSL host; it is not necessarily a valid local path.
    DirectoryChanged(String),
    Bell,
}

/// Maximum title length kept after sanitizing.
const MAX_TITLE_CHARS: usize = 256;

struct Effects {
    /// Bytes the terminal wants written back to the PTY (query replies).
    replies: Vec<u8>,
    events: Vec<TerminalEvent>,
    size: GridSize,
    cell_px: (u32, u32),
}

impl effect::OnPtyWrite for Effects {
    fn on_pty_write(&mut self, _t: &Terminal<'_>, data: &[u8]) {
        self.replies.extend_from_slice(data);
    }
}

impl effect::OnBell for Effects {
    fn on_bell(&mut self, _t: &Terminal<'_>) {
        self.events.push(TerminalEvent::Bell);
    }
}

impl effect::OnTitleChanged for Effects {
    fn on_title_changed(&mut self, t: &Terminal<'_>) {
        if let Ok(title) = t.title() {
            self.events
                .push(TerminalEvent::TitleChanged(sanitize_display_text(title)));
        }
    }
}

impl effect::OnPwdChanged for Effects {
    fn on_pwd_changed(&mut self, t: &Terminal<'_>) {
        if let Ok(pwd) = t.pwd() {
            self.events
                .push(TerminalEvent::DirectoryChanged(sanitize_display_text(pwd)));
        }
    }
}

impl effect::OnSize for Effects {
    fn on_size(&mut self, _t: &Terminal<'_>) -> Option<SizeReportSize> {
        Some(SizeReportSize {
            rows: self.size.rows,
            columns: self.size.cols,
            cell_width: self.cell_px.0,
            cell_height: self.cell_px.1,
        })
    }
}

impl effect::OnXtversion for Effects {
    fn on_xtversion<'t>(&mut self, _t: &'t Terminal<'_>) -> Option<&'t [u8]> {
        Some(concat!("terminal ", env!("CARGO_PKG_VERSION")).as_bytes())
    }
}

impl effect::OnDeviceAttributes for Effects {
    fn on_device_attributes(&mut self, _t: &Terminal<'_>) -> Option<effect::DeviceAttributes> {
        Some(effect::DeviceAttributes {
            primary: effect::PrimaryDeviceAttributes::new(
                effect::ConformanceLevel::VT220,
                &[
                    effect::DeviceAttributeFeature::COLUMNS_132,
                    effect::DeviceAttributeFeature::SELECTIVE_ERASE,
                    effect::DeviceAttributeFeature::ANSI_COLOR,
                ],
            ),
            secondary: effect::SecondaryDeviceAttributes {
                device_type: effect::DeviceType::VT220,
                firmware_version: 1,
                rom_cartridge: 0,
            },
            tertiary: effect::TertiaryDeviceAttributes::default(),
        })
    }
}

/// Strip control characters and cap the length of strings that terminal
/// output can set (titles, directories) before they reach the UI.
pub fn sanitize_display_text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub struct EngineOptions {
    pub size: GridSize,
    pub scrollback_lines: usize,
    pub cell_px: (u32, u32),
    /// `None` keeps Ghostty's built-in colors.
    pub colors: Option<ColorScheme>,
    /// Shape the cursor has until a program changes it (DECSCUSR), and
    /// returns to on `CSI 0 q`.
    pub cursor_shape: CursorShape,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            size: GridSize { cols: 80, rows: 24 },
            scrollback_lines: 10_000,
            cell_px: (8, 16),
            colors: None,
            cursor_shape: CursorShape::Block,
        }
    }
}

pub struct Engine {
    // Field order matters for drop order: helpers before the terminal.
    pointer: Pointer,
    key_event: key::Event<'static>,
    key_encoder: key::Encoder<'static>,
    cells: CellIterator<'static>,
    rows: RowIterator<'static>,
    render_state: RenderState<'static>,
    terminal: Terminal<'static>,
    generation: u64,
    layout_epoch: u64,
    text_buf: String,
}

impl Engine {
    pub fn new(opts: EngineOptions) -> Result<Self> {
        let size = opts.size.clamped();
        let mut terminal = Terminal::new(size.cols, size.rows)?;
        terminal
            .set_scrollback_max_lines(Some(opts.scrollback_lines))?
            .set_terminfo_name("xterm-256color")?;
        terminal.resize(size.cols, size.rows, opts.cell_px.0, opts.cell_px.1)?;
        terminal
            .register_effects(Effects {
                replies: Vec::new(),
                events: Vec::new(),
                size,
                cell_px: opts.cell_px,
            })?
            .with_on_pty_write()?
            .with_on_bell()?
            .with_on_title_changed()?
            .with_on_pwd_changed()?
            .with_on_size()?
            .with_on_xtversion()?
            .with_on_device_attributes()?;
        // OSC 52 clipboard read/write callbacks are intentionally not
        // registered: clipboard access from terminal output is denied.

        let mut engine = Self {
            pointer: Pointer::new()?,
            key_event: key::Event::new()?,
            key_encoder: key::Encoder::new()?,
            cells: CellIterator::new()?,
            rows: RowIterator::new()?,
            render_state: RenderState::new()?,
            terminal,
            generation: 0,
            layout_epoch: 0,
            text_buf: String::with_capacity(16),
        };
        if opts.colors.is_some() {
            engine.set_colors(opts.colors.as_ref())?;
        }
        if opts.cursor_shape != CursorShape::Block {
            engine.set_default_cursor_shape(opts.cursor_shape)?;
        }
        Ok(engine)
    }

    /// Replace the default colors (`None` restores Ghostty's own). Colors a
    /// program set with OSC sequences keep precedence until it resets them.
    /// Palette indices 16-255 stay the standard xterm cube and ramp.
    pub fn set_colors(&mut self, scheme: Option<&ColorScheme>) -> Result<()> {
        // Unsetting an option does not bring back the built-in value, so
        // "no scheme" is written out as Ghostty's own colors.
        let scheme = scheme.copied().unwrap_or_else(ColorScheme::ghostty_default);
        let mut palette = Palette::default();
        for (slot, color) in palette.0.iter_mut().zip(scheme.ansi) {
            *slot = color.into();
        }
        self.terminal
            .set_default_fg_color(Some(scheme.foreground.into()))?
            .set_default_bg_color(Some(scheme.background.into()))?
            .set_default_cursor_color(Some(scheme.cursor.into()))?
            .set_default_color_palette(Some(palette))?;
        Ok(())
    }

    /// Set the cursor's default shape and switch to it now. A shape a
    /// program chose (DECSCUSR) is replaced; programs that care, like
    /// editors, set theirs again on their next mode change.
    pub fn set_default_cursor_shape(&mut self, shape: CursorShape) -> Result<()> {
        let style = match shape {
            CursorShape::Block => CursorStyle::Block,
            CursorShape::HollowBlock => CursorStyle::BlockHollow,
            CursorShape::Bar => CursorStyle::Bar,
            CursorShape::Underline => CursorStyle::Underline,
        };
        self.terminal.set_default_cursor_style(Some(style))?;
        // The option only takes effect on a DECSCUSR reset.
        self.terminal.vt_write(b"\x1b[0 q");
        Ok(())
    }

    /// Feed raw PTY output. Malformed input never fails; Ghostty keeps
    /// state consistent and logs internally.
    pub fn write(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
    }

    /// Bytes the terminal generated in response to queries since the last
    /// call. These belong on the PTY writer, never in the UI.
    pub fn take_replies(&mut self) -> Vec<u8> {
        self.effects_mut()
            .map(|e| std::mem::take(&mut e.replies))
            .unwrap_or_default()
    }

    pub fn drain_events(&mut self) -> Vec<TerminalEvent> {
        self.effects_mut()
            .map(|e| std::mem::take(&mut e.events))
            .unwrap_or_default()
    }

    fn effects_mut(&mut self) -> Option<&mut Effects> {
        self.terminal.effect_handler_mut::<Effects>().ok()
    }

    pub fn size(&self) -> Result<GridSize> {
        Ok(GridSize {
            cols: self.terminal.cols()?,
            rows: self.terminal.rows()?,
        })
    }

    pub fn resize(&mut self, size: GridSize, cell_px: (u32, u32), layout_epoch: u64) -> Result<()> {
        let size = size.clamped();
        self.terminal
            .resize(size.cols, size.rows, cell_px.0, cell_px.1)?;
        if let Some(e) = self.effects_mut() {
            e.size = size;
            e.cell_px = cell_px;
        }
        self.layout_epoch = layout_epoch;
        Ok(())
    }

    /// Scroll so that `row` (0 = top of scrollback) is the first visible row.
    pub fn scroll_to_row(&mut self, row: usize) -> Result<()> {
        self.terminal.scroll_viewport(ScrollViewport::Row(row))?;
        Ok(())
    }

    /// Scroll the viewport by `lines` (negative = into history).
    pub fn scroll(&mut self, lines: isize) -> Result<()> {
        self.terminal
            .scroll_viewport(ScrollViewport::Delta(lines))?;
        Ok(())
    }

    pub fn scroll_to_bottom(&mut self) -> Result<()> {
        self.terminal.scroll_viewport(ScrollViewport::Bottom)?;
        Ok(())
    }

    pub fn mode(&self, mode: Mode) -> Result<bool> {
        Ok(self.terminal.mode(mode)?)
    }

    /// Encode a key press using the terminal's current modes (cursor key
    /// mode, keypad mode, Kitty keyboard flags, ...).
    pub fn encode_key(&mut self, input: &KeyInput) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let Some(key) = map_key(input.code) else {
            // Unknown physical key: fall back to its text, if any.
            if let Some(t) = &input.text {
                out.extend_from_slice(t.as_bytes());
            }
            return Ok(out);
        };
        let mods = map_mods(input);
        let mut consumed = key::Mods::empty();
        if input.text.is_some() && input.mods.shift {
            consumed |= key::Mods::SHIFT;
        }
        let unshifted = match input.code {
            KeyCode::Char(c) => c,
            KeyCode::Space => ' ',
            _ => '\0',
        };
        self.key_event
            .set_action(if input.repeat {
                key::Action::Repeat
            } else {
                key::Action::Press
            })
            .set_key(key)
            .set_mods(mods)
            .set_consumed_mods(consumed)
            .set_unshifted_codepoint(unshifted)
            .set_utf8(input.text.clone());
        self.key_encoder
            .set_options_from_terminal(&self.terminal)
            .encode_to_vec(&self.key_event, &mut out)?;
        if out.is_empty()
            && let Some(t) = &input.text
        {
            out.extend_from_slice(t.as_bytes());
        }
        Ok(out)
    }

    /// Encode committed text (from the platform text/IME path).
    pub fn encode_text(&self, text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    /// Encode pasted text, honoring bracketed paste mode. Unsafe control
    /// bytes are neutralized by Ghostty's paste encoder.
    pub fn encode_paste(&self, text: &str) -> Result<Vec<u8>> {
        let bracketed = self.terminal.mode(Mode::BRACKETED_PASTE)?;
        let mut data = text.as_bytes().to_vec();
        let mut buf = vec![0u8; data.len() + 16];
        let n = match libghostty_vt::paste::encode(&mut data, bracketed, &mut buf) {
            Ok(n) => n,
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                buf.resize(required, 0);
                let mut data = text.as_bytes().to_vec();
                libghostty_vt::paste::encode(&mut data, bracketed, &mut buf)?
            }
            Err(e) => return Err(e.into()),
        };
        buf.truncate(n);
        Ok(buf)
    }

    /// Encode a focus change if the application enabled focus reporting
    /// (mode 1004); empty otherwise.
    pub fn encode_focus(&self, focused: bool) -> Result<Vec<u8>> {
        if !self.terminal.mode(Mode::FOCUS_EVENT)? {
            return Ok(Vec::new());
        }
        let event = if focused {
            focus::Event::Gained
        } else {
            focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        let n = event.encode(&mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// Handle a pointer event: report it to the application when it asked
    /// for mouse tracking (unless Shift is held), otherwise drive selection,
    /// scrollback or alternate-scroll.
    pub fn mouse(&mut self, m: &MouseInput) -> Result<MouseOutcome> {
        let report = self.terminal.is_mouse_tracking()? && !m.mods.shift;
        let mut out = MouseOutcome::default();
        match m.kind {
            MouseKind::Press(b) => self.pointer.held |= button_bit(b),
            MouseKind::Release(b) => self.pointer.held &= !button_bit(b),
            _ => {}
        }
        match m.kind {
            MouseKind::Press(MouseButton::Left) if !report => {
                self.select_press(m)?;
                out.redraw = true;
            }
            MouseKind::Move {
                held: Some(MouseButton::Left),
            } if self.pointer.selecting => {
                self.select_drag(m)?;
                out.redraw = true;
            }
            MouseKind::Release(MouseButton::Left) if self.pointer.selecting => {
                self.select_release(m)?;
                out.pty = self.click_to_move(m)?;
            }
            MouseKind::Wheel(lines) => self.wheel(m, lines, report, &mut out)?,
            _ if report => self.report_mouse(m, &mut out.pty)?,
            _ => {}
        }
        Ok(out)
    }

    fn viewport_cell(&self, g: &SurfaceGeometry, x: f32, y: f32) -> Result<(u16, u16)> {
        Ok(g.cell_at(x, y, self.terminal.cols()?, self.terminal.rows()?))
    }

    fn select_press(&mut self, m: &MouseInput) -> Result<()> {
        let (col, row) = self.viewport_cell(&m.geometry, m.x, m.y)?;
        let p = &mut self.pointer;
        let grid_ref = self.terminal.grid_ref(Point::Viewport(Coordinate {
            x: col,
            y: u32::from(row),
        }))?;
        let selection = p
            .press
            .set_repeat_distance(f64::from(m.geometry.cell_width.max(4)))?
            .set_time(m.time.saturating_duration_since(p.epoch))?
            .set_position(f64::from(m.x), f64::from(m.y))?
            .apply(&mut p.gesture, &self.terminal, grid_ref)?;
        self.terminal.set_selection(selection)?;
        p.selecting = true;
        p.autoscroll = None;
        Ok(())
    }

    fn select_drag(&mut self, m: &MouseInput) -> Result<()> {
        let (col, row) = self.viewport_cell(&m.geometry, m.x, m.y)?;
        let geometry = gesture_geometry(&m.geometry, self.terminal.cols()?);
        // Alt+drag selects a rectangle (as in Windows Terminal).
        let rectangle = m.mods.alt;
        let p = &mut self.pointer;
        let grid_ref = self.terminal.grid_ref(Point::Viewport(Coordinate {
            x: col,
            y: u32::from(row),
        }))?;
        let selection = p
            .drag
            .set_rectangle(rectangle)?
            .set_position(f64::from(m.x), f64::from(m.y))?
            .apply(&mut p.gesture, &self.terminal, grid_ref, geometry)?;
        self.terminal.set_selection(selection)?;
        p.autoscroll = match p.gesture.autoscroll(&self.terminal)? {
            Autoscroll::None => None,
            _ => Some(AutoscrollState {
                x: m.x,
                y: m.y,
                geometry: m.geometry,
                rectangle,
            }),
        };
        Ok(())
    }

    fn select_release(&mut self, m: &MouseInput) -> Result<()> {
        let (col, row) = self.viewport_cell(&m.geometry, m.x, m.y)?;
        let p = &mut self.pointer;
        let grid_ref = self
            .terminal
            .grid_ref(Point::Viewport(Coordinate {
                x: col,
                y: u32::from(row),
            }))
            .ok();
        p.release.apply(&mut p.gesture, &self.terminal, grid_ref)?;
        p.selecting = false;
        p.autoscroll = None;
        Ok(())
    }

    /// Arrow keys that move the shell's cursor to the clicked cell.
    ///
    /// Only for a plain single click (no drag, no modifiers) on the line the
    /// cursor is on, including rows soft-wrapped into it, on the primary
    /// screen with the viewport at the bottom. Moving right stops at the end
    /// of the text and before dim text (PSReadLine's inline prediction), so
    /// clicking past the input never accepts a suggestion.
    fn click_to_move(&mut self, m: &MouseInput) -> Result<Vec<u8>> {
        let none = Vec::new();
        let p = &self.pointer;
        if m.mods != Modifiers::default()
            || p.gesture.click_count(&self.terminal)? != 1
            || p.gesture.dragged(&self.terminal)?
            || self.terminal.selection()?.is_some()
            || self.terminal.active_screen()? != Screen::Primary
            || !self.terminal.viewport_active()?
            || !self.terminal.is_cursor_visible()?
        {
            return Ok(none);
        }
        let cols = usize::from(self.terminal.cols()?);
        let (tc, tr) = self.viewport_cell(&m.geometry, m.x, m.y)?;
        let (cc, cr) = (self.terminal.cursor_x()?, self.terminal.cursor_y()?);
        let (lo, hi) = (tr.min(cr), tr.max(cr));
        for row in lo..hi {
            if !self.cell_info(0, row)?.wrapped {
                return Ok(none);
            }
        }
        let pos = |c: u16, r: u16| usize::from(r) * cols + usize::from(c);
        let at = |i: usize| ((i % cols) as u16, (i / cols) as u16);
        let cursor = pos(cc, cr);
        let mut target = pos(tc, tr);
        // The right half of a wide character means the character itself.
        if target > 0 && self.cell_info(tc, tr)?.spacer {
            target -= 1;
        }

        let (code, count) = if target < cursor {
            let mut n = 0;
            for i in target..cursor {
                let (c, r) = at(i);
                if !self.cell_info(c, r)?.spacer {
                    n += 1;
                }
            }
            (KeyCode::Left, n)
        } else {
            // Count characters up to the target, but never past the last
            // real text or into dim (suggestion) text.
            let (mut n, mut n_text) = (0, 0);
            for i in cursor..target {
                let (c, r) = at(i);
                let info = self.cell_info(c, r)?;
                if info.faint {
                    break;
                }
                if info.spacer {
                    continue;
                }
                n += 1;
                if info.text {
                    n_text = n;
                }
            }
            (KeyCode::Right, n_text)
        };
        let key = KeyInput::new(code, Modifiers::default());
        let mut out = Vec::new();
        for _ in 0..count.min(4096) {
            out.extend_from_slice(&self.encode_key(&key)?);
        }
        Ok(out)
    }

    fn cell_info(&self, col: u16, row: u16) -> Result<CellInfo> {
        let r = self.terminal.grid_ref(Point::Viewport(Coordinate {
            x: col,
            y: u32::from(row),
        }))?;
        let cell = r.cell()?;
        let spacer = matches!(cell.wide()?, CellWide::SpacerTail | CellWide::SpacerHead);
        let faint = cell.has_styling()? && r.style()?.faint;
        Ok(CellInfo {
            text: cell.has_text()?,
            spacer,
            faint,
            wrapped: r.row()?.is_wrapped()?,
        })
    }

    /// True while a selection drag wants the viewport to keep scrolling.
    pub fn autoscroll_active(&self) -> bool {
        self.pointer.autoscroll.is_some()
    }

    /// Scroll one line in the drag direction and extend the selection.
    /// Returns whether anything changed.
    pub fn autoscroll_tick(&mut self) -> Result<bool> {
        let Some(a) = self.pointer.autoscroll else {
            return Ok(false);
        };
        let (col, row) = self.viewport_cell(&a.geometry, a.x, a.y)?;
        let geometry = gesture_geometry(&a.geometry, self.terminal.cols()?);
        let p = &mut self.pointer;
        let selection = p
            .tick
            .set_position(f64::from(a.x), f64::from(a.y))?
            .set_rectangle(a.rectangle)?
            .apply(
                &mut p.gesture,
                &self.terminal,
                Coordinate {
                    x: col,
                    y: u32::from(row),
                },
                geometry,
            )?;
        if let Some(selection) = selection {
            self.terminal.set_selection(Some(selection))?;
        }
        if p.gesture.autoscroll(&self.terminal)? == Autoscroll::None {
            p.autoscroll = None;
        }
        Ok(true)
    }

    fn wheel(
        &mut self,
        m: &MouseInput,
        lines: i32,
        report: bool,
        out: &mut MouseOutcome,
    ) -> Result<()> {
        if lines == 0 {
            return Ok(());
        }
        if report {
            let button = if lines > 0 {
                mouse::Button::Four
            } else {
                mouse::Button::Five
            };
            for _ in 0..lines.unsigned_abs().min(64) {
                self.encode_mouse(m, mouse::Action::Press, Some(button), &mut out.pty)?;
            }
            return Ok(());
        }
        let alternate = self.terminal.active_screen()? == Screen::Alternate;
        if alternate && self.terminal.mode(Mode::ALT_SCROLL)? {
            // Alternate scroll: the wheel moves the cursor in full-screen
            // programs (less, man) that did not ask for mouse reports.
            let code = if lines > 0 {
                KeyCode::Up
            } else {
                KeyCode::Down
            };
            let key = KeyInput::new(code, Modifiers::default());
            for _ in 0..lines.unsigned_abs().min(64) {
                let bytes = self.encode_key(&key)?;
                out.pty.extend_from_slice(&bytes);
            }
            return Ok(());
        }
        self.terminal
            .scroll_viewport(ScrollViewport::Delta(-(lines as isize)))?;
        out.redraw = true;
        Ok(())
    }

    fn report_mouse(&mut self, m: &MouseInput, out: &mut Vec<u8>) -> Result<()> {
        let (action, button) = match m.kind {
            MouseKind::Press(b) => (mouse::Action::Press, Some(ghostty_button(b))),
            MouseKind::Release(b) => (mouse::Action::Release, Some(ghostty_button(b))),
            MouseKind::Move { held } => (mouse::Action::Motion, held.map(ghostty_button)),
            MouseKind::Wheel(_) => return Ok(()),
        };
        self.encode_mouse(m, action, button, out)
    }

    fn encode_mouse(
        &mut self,
        m: &MouseInput,
        action: mouse::Action,
        button: Option<mouse::Button>,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let g = m.geometry;
        let rows = u32::from(self.terminal.rows()?);
        let cols = u32::from(self.terminal.cols()?);
        let size = mouse::EncoderSize {
            screen_width: g.width.max(1),
            screen_height: g.height.max(1),
            cell_width: g.cell_width.max(1),
            cell_height: g.cell_height.max(1),
            padding_top: g.padding_top,
            padding_left: g.padding_left,
            padding_bottom: g
                .height
                .saturating_sub(g.padding_top + rows * g.cell_height),
            padding_right: g.width.saturating_sub(g.padding_left + cols * g.cell_width),
        };
        let p = &mut self.pointer;
        p.event
            .set_action(action)
            .set_button(button)
            .set_mods(mods_to_ghostty(m.mods))
            .set_position(mouse::Position { x: m.x, y: m.y });
        p.encoder
            .set_options_from_terminal(&self.terminal)
            .set_size(size)?
            .set_any_button_pressed(p.held != 0);
        p.encoder.encode_to_vec(&p.event, out)?;
        Ok(())
    }

    /// Clear the selection. Returns whether one existed.
    pub fn clear_selection(&mut self) -> Result<bool> {
        if self.terminal.selection()?.is_none() {
            return Ok(false);
        }
        self.terminal.set_selection(None)?;
        Ok(true)
    }

    /// Plain text of the current selection, with soft-wrapped lines joined
    /// and trailing spaces trimmed. `None` when nothing is selected.
    pub fn selection_text(&self) -> Result<Option<String>> {
        let Some(selection) = self.terminal.selection()? else {
            return Ok(None);
        };
        let mut formatter = Formatter::new(&self.terminal)?;
        formatter
            .set_format(Format::Plain)?
            .set_unwrap(true)?
            .set_trim(true)?
            .set_selection(Some(selection))?;
        let bytes = formatter.format_alloc(None)?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// Select the visible text of the whole screen and scrollback.
    pub fn select_all(&mut self) -> Result<()> {
        let selection = self.terminal.select_all()?;
        self.terminal.set_selection(selection)?;
        Ok(())
    }

    /// Build an owned snapshot of the visible viewport.
    pub fn snapshot(&mut self) -> Result<RenderSnapshot> {
        self.generation += 1;
        let scrollback_rows = self.terminal.scrollback_rows().unwrap_or(0);
        let at_bottom = self.terminal.viewport_active().unwrap_or(true);
        let scrollbar = self
            .terminal
            .scrollbar()
            .map(|s| ScrollbarState {
                total: s.total,
                offset: s.offset,
                len: s.len,
            })
            .unwrap_or_default();
        let modes = InputModes {
            has_selection: matches!(self.terminal.selection(), Ok(Some(_))),
            mouse_tracking: self.terminal.is_mouse_tracking().unwrap_or(false),
            bracketed_paste: self.terminal.mode(Mode::BRACKETED_PASTE).unwrap_or(false),
            shell_prompt: false,
        };

        let snap = self.render_state.update(&self.terminal)?;
        let colors = snap.colors()?;
        let default_fg: Rgb = colors.foreground.into();
        let default_bg: Rgb = colors.background.into();
        let size = GridSize {
            cols: snap.cols()?,
            rows: snap.rows()?,
        };

        let cursor_state = snap.cursor()?;
        let cursor = match (cursor_state.visible, cursor_state.viewport) {
            (true, Some(vp)) => Some(Cursor {
                col: vp.x,
                row: vp.y,
                shape: match cursor_state.visual_style {
                    CursorStyle::Bar => CursorShape::Bar,
                    CursorStyle::Underline => CursorShape::Underline,
                    CursorStyle::BlockHollow => CursorShape::HollowBlock,
                    _ => CursorShape::Block,
                },
                blinking: cursor_state.blinking,
                color: colors.cursor.map(Into::into),
                at_wide_tail: vp.at_wide_tail,
            }),
            _ => None,
        };

        let mut lines = Vec::with_capacity(size.rows as usize);
        let mut rows = self.rows.update(&snap)?;
        while let Some(row) = rows.next() {
            let wrapped = row.raw_row().and_then(|r| r.is_wrapped()).unwrap_or(false);
            let mut cells_out = Vec::with_capacity(size.cols as usize);
            let mut cells = self.cells.update(row)?;
            while let Some(cell) = cells.next() {
                let width = match cell.raw_cell().and_then(|c| c.wide()) {
                    Ok(CellWide::Wide) => CellWidth::WideLeading,
                    Ok(CellWide::SpacerTail) => CellWidth::WideContinuation,
                    _ => CellWidth::Single,
                };
                if width == CellWidth::WideContinuation {
                    self.text_buf.clear();
                } else {
                    cell.graphemes_utf8(&mut self.text_buf)?;
                }

                let mut fg: Rgb = cell.fg_color()?.map_or(default_fg, Into::into);
                let mut bg: Option<Rgb> = cell.bg_color()?.map(Into::into);
                let mut style = CellStyle::default();
                if cell.has_styling()? {
                    let s = cell.style()?;
                    if s.inverse {
                        let new_bg = fg;
                        fg = bg.unwrap_or(default_bg);
                        bg = Some(new_bg);
                    }
                    style = CellStyle {
                        bold: s.bold,
                        italic: s.italic,
                        faint: s.faint,
                        underline: match s.underline {
                            Underline::None => UnderlineKind::None,
                            Underline::Double => UnderlineKind::Double,
                            Underline::Curly => UnderlineKind::Curly,
                            Underline::Dotted => UnderlineKind::Dotted,
                            Underline::Dashed => UnderlineKind::Dashed,
                            _ => UnderlineKind::Single,
                        },
                        underline_color: match s.underline_color {
                            StyleColor::None => None,
                            StyleColor::Palette(i) => Some(colors.palette[usize::from(i.0)].into()),
                            StyleColor::Rgb(c) => Some(Rgb::new(c.r, c.g, c.b)),
                        },
                        strikethrough: s.strikethrough,
                        invisible: s.invisible,
                    };
                }
                if cell.is_selected()? {
                    let new_bg = fg;
                    fg = bg.unwrap_or(default_bg);
                    bg = Some(new_bg);
                }
                cells_out.push(Cell {
                    text: self.text_buf.clone(),
                    foreground: fg,
                    background: bg,
                    style,
                    width,
                });
            }
            lines.push(RenderLine {
                cells: cells_out,
                wrapped,
            });
        }
        snap.clean()?;

        Ok(RenderSnapshot {
            size,
            lines,
            cursor,
            default_foreground: default_fg,
            default_background: default_bg,
            ansi: std::array::from_fn(|i| colors.palette[i].into()),
            generation: self.generation,
            layout_epoch: self.layout_epoch,
            viewport: ViewportState {
                scrollback_rows,
                at_bottom,
                scrollbar,
            },
            modes,
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Release the gesture's tracked grid references while the terminal
        // is still alive (otherwise they linger until the terminal drops).
        self.pointer.gesture.reset(&self.terminal);
    }
}

fn map_mods(input: &KeyInput) -> key::Mods {
    mods_to_ghostty(input.mods)
}

fn mods_to_ghostty(mods: Modifiers) -> key::Mods {
    let mut m = key::Mods::empty();
    if mods.shift {
        m |= key::Mods::SHIFT;
    }
    if mods.ctrl {
        m |= key::Mods::CTRL;
    }
    if mods.alt {
        m |= key::Mods::ALT;
    }
    if mods.super_key {
        m |= key::Mods::SUPER;
    }
    m
}

fn map_key(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::Char(c) => match c {
            'a'..='z' => Key::try_from(Key::A as i32 + (c as i32 - 'a' as i32)).ok()?,
            '0'..='9' => Key::try_from(Key::Digit0 as i32 + (c as i32 - '0' as i32)).ok()?,
            '`' => Key::Backquote,
            '\\' => Key::Backslash,
            '[' => Key::BracketLeft,
            ']' => Key::BracketRight,
            ',' => Key::Comma,
            '=' => Key::Equal,
            '-' => Key::Minus,
            '.' => Key::Period,
            '\'' => Key::Quote,
            ';' => Key::Semicolon,
            '/' => Key::Slash,
            _ => return None,
        },
        KeyCode::Space => Key::Space,
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Escape => Key::Escape,
        KeyCode::Up => Key::ArrowUp,
        KeyCode::Down => Key::ArrowDown,
        KeyCode::Left => Key::ArrowLeft,
        KeyCode::Right => Key::ArrowRight,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::F(n @ 1..=24) => Key::try_from(Key::F1 as i32 + i32::from(n) - 1).ok()?,
        KeyCode::F(_) => return None,
    })
}
