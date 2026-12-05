//! Terminal engine adapter and session lifecycle. No UI dependencies.

pub mod engine;
pub mod input;
pub mod session;
pub mod shell_integration;
pub mod snapshot;

pub use engine::{
    AUTOSCROLL_INTERVAL, Engine, EngineError, EngineOptions, MouseOutcome, TerminalEvent,
    sanitize_display_text,
};
pub use input::{
    KeyCode, KeyInput, Modifiers, MouseButton, MouseInput, MouseKind, SurfaceGeometry,
};
pub use session::{Notifier, SessionCommand, SessionEvent, SessionHandle, SessionOptions};
pub use shell_integration::{CommandNames, CompletionItem, Completions};
pub use snapshot::{
    Cell, CellStyle, CellWidth, ColorScheme, Cursor, CursorShape, GridSize, InputModes, RenderLine,
    RenderSnapshot, Rgb, ScrollbarState, UnderlineKind, ViewportState,
};
pub use terminal_pty::{SpawnSpec, find_executable, resolve_default_shell};
