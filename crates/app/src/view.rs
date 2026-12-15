//! The terminal view: owns one session, routes keyboard, text/IME, mouse
//! and clipboard input, and hosts the custom drawing element.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    Font, FontFallbacks, IntoElement, KeyDownEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, PromptLevel, Render, ScrollDelta, ScrollWheelEvent, Size, Subscription, Task,
    UTF16Selection, Window, div, font, prelude::*, px,
};
use terminal_core::{
    EngineOptions, GridSize, InputModes, KeyCode, Modifiers, MouseButton, MouseInput, MouseKind,
    RenderSnapshot, SessionCommand, SessionEvent, SessionHandle, SessionOptions, SurfaceGeometry,
};

use crate::editor::compose::{Composed, EditorFrame, compose};
use crate::editor::history::parse_psreadline;
use crate::editor::{self, Editor};
use crate::element::{TerminalElement, rgb_to_hsla};
use crate::keybindings::Action;
use crate::keys;
use crate::palette::ColorPalette;
use crate::profiles::Profile;
use crate::scrollbar::{self, BarGeometry};
use crate::settings::{Settings, TextCursorStyle};
use crate::wallpaper::Wallpaper;

pub const PADDING: Pixels = px(8.);
/// Typing pause before the command name at the caret can be marked
/// unknown, so a word is not flagged while it is still being typed.
const TYPING_PAUSE: Duration = Duration::from_millis(500);
pub const PREFERRED_FONTS: &[&str] = &["Cascadia Mono", "Consolas", "Courier New"];

/// Cell geometry in logical pixels, snapped to whole device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: Pixels,
    pub height: Pixels,
    pub ascent: Pixels,
    pub descent: Pixels,
}

/// Where the element drew the grid in the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub bounds: Bounds<Pixels>,
    /// Top-left of cell (0, 0).
    pub origin: Point<Pixels>,
    pub metrics: CellMetrics,
    pub scale: f32,
}

/// Shortcuts the terminal handles itself instead of sending to the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Copy,
    Paste,
    SelectAll,
    ScrollPage(isize),
    ScrollLine(isize),
}

/// The terminal's part of the shortcuts; the workspace runs the rest.
fn shortcut(action: Action) -> Option<Shortcut> {
    Some(match action {
        Action::Copy => Shortcut::Copy,
        Action::Paste => Shortcut::Paste,
        Action::SelectAll => Shortcut::SelectAll,
        Action::ScrollPageUp => Shortcut::ScrollPage(-1),
        Action::ScrollPageDown => Shortcut::ScrollPage(1),
        Action::ScrollLineUp => Shortcut::ScrollLine(-1),
        Action::ScrollLineDown => Shortcut::ScrollLine(1),
        _ => return None,
    })
}

/// Whether pasting `text` should ask first: line breaks would run each line
/// as a command unless the application enabled bracketed paste.
pub fn paste_needs_confirmation(text: &str, bracketed: bool) -> bool {
    !bracketed && text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
}

/// What a terminal tells the tab that hosts it.
#[derive(Clone, Debug)]
pub enum TerminalViewEvent {
    /// The tab label may have changed (title or directory).
    TitleChanged,
    /// The git state of the working directory changed.
    GitChanged,
    /// The shell exited; the tab should close.
    Exited,
    /// Right-click (Shift+right-click while an application reports the
    /// mouse): open the context menu at this window position.
    ContextMenu(Point<Pixels>),
}

pub struct TerminalView {
    focus_handle: FocusHandle,
    session: Option<SessionHandle>,
    /// Title set by the shell or the running program.
    title: Option<String>,
    /// Working directory the shell last reported (OSC 7).
    cwd: Option<PathBuf>,
    /// Git state of `cwd`, `None` outside a repository.
    git: Option<crate::git::GitStatus>,
    /// A `git status` is running; `git_stale` asks for another after it.
    git_probe: Option<Task<()>>,
    git_stale: bool,
    /// The shell this terminal runs (splits of it run the same).
    profile: Profile,
    /// Directory to start the shell in.
    start_cwd: Option<PathBuf>,
    pub(crate) snapshot: Option<Arc<RenderSnapshot>>,
    pub(crate) font: Font,
    /// Font family from the settings (`None` = automatic).
    font_choice: Option<String>,
    pub(crate) font_size: Pixels,
    /// Palette last sent to the session.
    palette: ColorPalette,
    /// Cursor style last sent to the session.
    cursor_style: TextCursorStyle,
    grid: Option<GridSize>,
    cell_px: (u32, u32),
    layout_epoch: u64,
    pub(crate) marked_text: Option<String>,
    /// Geometry from the last prepaint (mouse mapping, IME placement).
    pub(crate) last_layout: Option<Layout>,
    pub(crate) error: Option<String>,
    scroll_remainder: f32,
    /// Button held since a press on the terminal; its moves and release are
    /// delivered even outside the surface (the window captures the mouse).
    pressed: Option<MouseButton>,
    /// Last focus state reported to the session.
    reported_focus: Option<bool>,
    paste_prompt_open: bool,
    /// Command line editor, active while the shell is at an integrated
    /// prompt (`InputModes::shell_prompt`).
    pub(crate) editor: Editor,
    /// Last submitted command, returned to the editor if the shell finds
    /// it unfinished.
    pending_submit: Option<String>,
    history_requested: bool,
    /// A left-button drag is selecting editor text.
    editor_drag: bool,
    /// Where the last frame drew the editor (hit testing, IME placement).
    editor_frame: std::cell::Cell<Option<EditorFrame>>,
    editor_caret: std::cell::Cell<Option<terminal_core::Cursor>>,
    /// Shell cursor at the current prompt: where the editor text starts.
    prompt_anchor: Option<terminal_core::Cursor>,
    /// Overlay scrollbar visibility.
    pub(crate) scrollbar: scrollbar::Fade,
    /// Dragging the scrollbar thumb, grabbed this far below its top.
    scrollbar_drag: Option<Pixels>,
    /// Last row requested while dragging (avoids duplicate commands).
    scrollbar_row: Option<usize>,
    _scrollbar_timer: Option<Task<()>>,
    /// Editor text at the last render (see `update_command_marks`).
    typed_text: String,
    /// Ends `editor.typing` once typing pauses.
    _typing_pause: Option<Task<()>>,
    /// Listing the programs on the shell's PATH.
    _path_listing: Option<Task<()>>,
    _updates: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TerminalView {
    pub fn new(
        profile: Profile,
        start_cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let look = Settings::get(cx).appearance_for(&profile.id);
        let font_choice = look.font_family.clone();
        let font_size = px(look.font_size);
        let palette = look.color_palette;
        let cursor_style = look.cursor_style;
        let font = pick_font(window, font_choice.as_deref());

        // Start the shell only after the window exists. Creating the
        // pseudo-console inside GPUI's window-construction callback lets
        // Windows deliver window messages while GPUI's window state is
        // borrowed ("RefCell already borrowed").
        cx.spawn_in(window, async move |this, cx| {
            let _ = this.update_in(cx, |view, window, cx| view.start_session(window, cx));
        })
        .detach();

        cx.on_app_quit(|this, _cx| {
            if let Some(session) = this.session.take() {
                session.shutdown(Duration::from_secs(2));
            }
            async {}
        })
        .detach();

        let subscriptions = vec![
            cx.observe_window_activation(window, |v, window, cx| {
                v.sync_focus(window);
                // Back from another app, which may have committed or
                // switched branches.
                if window.is_window_active() {
                    v.refresh_git(cx);
                }
            }),
            cx.on_focus(&focus_handle, window, |v, window, _| v.sync_focus(window)),
            cx.on_blur(&focus_handle, window, |v, window, _| v.sync_focus(window)),
            cx.observe_global_in::<Settings>(window, Self::apply_settings),
            cx.observe_global::<Wallpaper>(|_, cx| cx.notify()),
        ];

        Self {
            focus_handle,
            session: None,
            title: None,
            cwd: None,
            git: None,
            git_probe: None,
            git_stale: false,
            profile,
            start_cwd,
            snapshot: None,
            font,
            font_choice,
            font_size,
            palette,
            cursor_style,
            grid: None,
            cell_px: (8, 16),
            layout_epoch: 0,
            marked_text: None,
            last_layout: None,
            error: None,
            scroll_remainder: 0.,
            pressed: None,
            reported_focus: None,
            paste_prompt_open: false,
            editor: Editor::new(),
            pending_submit: None,
            history_requested: false,
            editor_drag: false,
            editor_frame: std::cell::Cell::new(None),
            editor_caret: std::cell::Cell::new(None),
            prompt_anchor: None,
            scrollbar: scrollbar::Fade::default(),
            scrollbar_drag: None,
            scrollbar_row: None,
            _scrollbar_timer: None,
            typed_text: String::new(),
            _typing_pause: None,
            _path_listing: None,
            _updates: None,
            _subscriptions: subscriptions,
        }
    }

    /// Font settings apply live (the element re-measures cells and the
    /// grid resizes); shell options apply to the next session.
    fn apply_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = Settings::get(cx).appearance_for(&self.profile.id);
        if look.font_family != self.font_choice {
            self.font_choice = look.font_family.clone();
            self.font = pick_font(window, self.font_choice.as_deref());
        }
        self.font_size = px(look.font_size);
        if look.color_palette != self.palette {
            self.palette = look.color_palette;
            if let Some(session) = &self.session {
                session.send(SessionCommand::SetColors(self.palette.scheme()));
            }
        }
        if look.cursor_style != self.cursor_style {
            self.cursor_style = look.cursor_style;
            if let Some(session) = &self.session {
                session.send(SessionCommand::SetCursorShape(self.cursor_style.shape()));
            }
        }
        // Fonts and the wallpaper tint are read when drawing.
        cx.notify();
    }

    fn start_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Coalescing wake-up channel: the worker only needs to say
        // "something changed"; a full channel means a wake-up is pending.
        let (tx, rx) = async_channel::bounded::<()>(1);
        let notifier = Arc::new(move || {
            let _ = tx.try_send(());
        });

        crate::startup::mark(crate::startup::Mark::ShellSpawn);
        let spawn = self.profile.spawn_spec(self.start_cwd.as_deref());
        tracing::info!(
            profile = %self.profile.name,
            program = %spawn.program.display(),
            args = ?spawn.args,
            "starting shell"
        );
        let settings = Settings::get(cx);
        let mut engine = EngineOptions {
            scrollback_lines: settings.scrollback_lines,
            colors: self.palette.scheme(),
            cursor_shape: self.cursor_style.shape(),
            ..EngineOptions::default()
        };
        if let Some(grid) = self.grid {
            engine.size = grid;
            engine.cell_px = self.cell_px;
        }
        match SessionHandle::spawn(
            SessionOptions {
                spawn,
                engine,
                input_editor: settings.input_editor,
            },
            notifier,
        ) {
            Ok(session) => {
                // Re-sync in case the layout changed while spawning.
                if let Some(grid) = self.grid {
                    session.send(SessionCommand::Resize {
                        size: grid,
                        cell_px: self.cell_px,
                        layout_epoch: self.layout_epoch,
                    });
                }
                self.session = Some(session);
                self.reported_focus = None;
                self.sync_focus(window);
                self._updates = Some(cx.spawn_in(window, async move |this, cx| {
                    while rx.recv().await.is_ok() {
                        if this
                            .update_in(cx, |view, window, cx| view.on_session_update(window, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
            Err(e) => {
                tracing::error!("failed to start shell: {e:#}");
                self.error = Some(format!("Failed to start shell: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn layout_matches(&self, grid: GridSize, layout: &Layout) -> bool {
        self.grid == Some(grid) && self.last_layout.as_ref() == Some(layout)
    }

    pub(crate) fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub fn git(&self) -> Option<&crate::git::GitStatus> {
        self.git.as_ref()
    }

    /// Re-read the git state of the working directory in the background.
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git_probe.is_some() {
            self.git_stale = true;
            return;
        }
        let Some(dir) = self.cwd.clone() else {
            if self.git.take().is_some() {
                cx.emit(TerminalViewEvent::GitChanged);
            }
            return;
        };
        self.git_stale = false;
        let probe = cx.background_spawn(async move { crate::git::probe(&dir) });
        self.git_probe = Some(cx.spawn(async move |this, cx| {
            let status = probe.await;
            tracing::debug!(?status, "git probe");
            let _ = this.update(cx, |view, cx| {
                view.git_probe = None;
                // A newer request (another directory, say) outdates this one.
                if !view.git_stale && view.git != status {
                    view.git = status;
                    cx.emit(TerminalViewEvent::GitChanged);
                }
                if view.git_stale {
                    view.refresh_git(cx);
                }
            });
        }));
    }

    /// Whether [`Self::suggest_command`] can put a command at the prompt:
    /// the shell is idle and nothing is typed.
    pub fn can_suggest_command(&self) -> bool {
        self.editor_active() && self.editor.text().is_empty()
    }

    /// Type `command` at the idle prompt for the user to finish and run,
    /// with the caret `back` bytes before its end.
    pub fn suggest_command(&mut self, command: &str, back: usize, cx: &mut Context<Self>) {
        if !self.can_suggest_command() {
            return;
        }
        self.editor.insert(command);
        self.editor.click(command.len().saturating_sub(back), false);
        self.reveal_prompt();
        cx.notify();
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Label for the tab: the program's own title, else the directory,
    /// else the profile's name.
    pub fn label(&self) -> String {
        tab_label(
            self.title.as_deref(),
            self.cwd.as_deref(),
            &self.profile.name,
        )
    }

    /// Stop the shell without blocking the UI (the tab is being closed).
    pub fn close(&mut self) {
        self._updates = None;
        if let Some(session) = self.session.take() {
            std::thread::spawn(move || session.shutdown(Duration::from_secs(2)));
        }
    }

    pub(crate) fn modes(&self) -> InputModes {
        self.snapshot.as_ref().map(|s| s.modes).unwrap_or_default()
    }

    fn send(&self, cmd: SessionCommand) {
        if let Some(s) = &self.session {
            s.send(cmd);
        }
    }

    fn on_session_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let events: Vec<_> = std::iter::from_fn(|| session.try_event()).collect();
        for event in events {
            match event {
                SessionEvent::TitleChanged(title) => {
                    self.title = (!title.trim().is_empty()).then_some(title);
                    cx.emit(TerminalViewEvent::TitleChanged);
                }
                SessionEvent::CopyText(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                SessionEvent::ProcessExited(code) => {
                    tracing::info!(?code, "shell exited; closing tab");
                    if let Some(s) = self.session.take() {
                        s.shutdown(Duration::from_secs(2));
                    }
                    cx.emit(TerminalViewEvent::Exited);
                    return;
                }
                SessionEvent::SpawnFailed(e) => {
                    self.error = Some(format!("Failed to start shell: {e}"));
                    self.session = None;
                    cx.notify();
                    return;
                }
                SessionEvent::Error(e) => tracing::warn!("session error: {e}"),
                SessionEvent::ShellHistory(path) => self.load_history(path, window, cx),
                SessionEvent::Typeahead(text) => {
                    self.editor.insert(&text);
                    cx.notify();
                }
                SessionEvent::Completions(c) => {
                    if self.editor.apply_completions(c) {
                        cx.notify();
                    }
                }
                SessionEvent::SubmitIncomplete => {
                    if let Some(cmd) = self.pending_submit.take() {
                        self.editor.restore_incomplete(&cmd);
                        cx.notify();
                    }
                }
                SessionEvent::DirectoryChanged(dir) => {
                    self.cwd = parse_directory(&dir);
                    cx.emit(TerminalViewEvent::TitleChanged);
                    self.refresh_git(cx);
                }
                // A command may have switched branches or changed files.
                SessionEvent::PromptShown => self.refresh_git(cx),
                SessionEvent::CommandNames(list) => {
                    let path = self.editor.commands.apply(&list);
                    self.list_path(path, cx);
                    cx.notify();
                }
                SessionEvent::Bell => {}
            }
        }
        let Some(session) = &self.session else { return };
        if let Some(snap) = session.latest_snapshot()
            && self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.generation != snap.generation)
        {
            crate::startup::mark(crate::startup::Mark::FirstOutput);
            if snap.modes.shell_prompt {
                crate::startup::mark(crate::startup::Mark::FirstPrompt);
            }
            if !snap.modes.shell_prompt {
                self.prompt_anchor = None;
                // A command is running: it may define or remove commands or
                // change PATH, so ask for an update at the next prompt.
                self.editor.commands.command_ran();
            } else if snap.viewport.at_bottom
                && let Some(c) = snap.cursor
            {
                // The shell hides its cursor while it redraws; keep the
                // last position so the editor does not flicker.
                self.prompt_anchor = Some(c);
                self.editor
                    .set_geometry(usize::from(c.col), usize::from(snap.size.cols));
            }
            // The view moved through history (wheel, keys, selection
            // autoscroll): show the scrollbar. Output arriving while pinned
            // to the bottom also moves the offset; that does not count.
            let scrolled = self.snapshot.as_ref().is_some_and(|prev| {
                let (p, n) = (prev.viewport, snap.viewport);
                p.scrollbar.offset != n.scrollbar.offset
                    && !(p.at_bottom && n.at_bottom)
                    && n.scrollbar.scrollable()
            });
            self.snapshot = Some(snap);
            cx.notify();
            if scrolled {
                self.show_scrollbar(cx);
            }
        }
    }

    pub(crate) fn scrollbar_geometry(&self) -> Option<BarGeometry> {
        let l = self.last_layout?;
        scrollbar::geometry(l.bounds, self.snapshot.as_ref()?.viewport.scrollbar)
    }

    /// Show the scrollbar and schedule the redraw that starts its fade.
    fn show_scrollbar(&mut self, cx: &mut Context<Self>) {
        self.scrollbar.bump(Instant::now());
        self._scrollbar_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(scrollbar::HOLD).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
        cx.notify();
    }

    fn drag_scrollbar(&mut self, y: Pixels, grab: Pixels) {
        let (Some(g), Some(snap)) = (self.scrollbar_geometry(), self.snapshot.as_ref()) else {
            return;
        };
        let row = g.row_for(y, grab, snap.viewport.scrollbar);
        if self.scrollbar_row != Some(row) {
            self.scrollbar_row = Some(row);
            self.send(SessionCommand::ScrollTo(row));
        }
    }

    /// Read the shell's history file once, off the UI thread.
    fn load_history(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.history_requested, true) {
            return;
        }
        let read = cx.background_spawn(async move {
            let content = std::fs::read(&path).ok()?;
            Some(parse_psreadline(&String::from_utf8_lossy(&content)))
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some(entries) = read.await {
                tracing::debug!(entries = entries.len(), "shell history loaded");
                let _ = this.update(cx, |view, _| view.editor.history.load(entries));
            }
        })
        .detach();
    }

    /// Keep the unknown-command marks current: ask the shell for its command
    /// lists when they are missing or a command ran, and hold back the mark
    /// on the name being typed until typing pauses.
    fn update_command_marks(&mut self, cx: &mut Context<Self>) {
        if !self.editor_active() {
            return;
        }
        if let Some(full) = self.editor.commands.request() {
            self.send(SessionCommand::RequestCommandNames { full });
        }
        if self.editor.text() != self.typed_text {
            self.typed_text = self.editor.text().to_owned();
            self.editor.typing = true;
            self._typing_pause = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TYPING_PAUSE).await;
                let _ = this.update(cx, |view, cx| {
                    view.editor.typing = false;
                    cx.notify();
                });
            }));
        }
    }

    /// List the programs on the shell's PATH in the background.
    fn list_path(&mut self, path: (String, String), cx: &mut Context<Self>) {
        let listing = cx.background_executor().spawn({
            let (dirs, exts) = path.clone();
            async move { crate::editor::commands::list_path(&dirs, &exts) }
        });
        self._path_listing = Some(cx.spawn(async move |this, cx| {
            let names = listing.await;
            let _ = this.update(cx, |view, cx| {
                view.editor.commands.set_path(path, names);
                cx.notify();
            });
        }));
    }

    /// The editor owns keyboard and text input (shell idle at its prompt).
    pub(crate) fn editor_active(&self) -> bool {
        self.modes().shell_prompt
    }

    /// The grid with the editor drawn in, when it is active and on screen.
    /// Records where it was drawn for mouse and IME placement.
    pub(crate) fn compose_editor(&self, snap: &RenderSnapshot) -> Option<Composed> {
        let composed = snap
            .modes
            .shell_prompt
            .then(|| {
                let anchor = self.prompt_anchor.filter(|_| snap.viewport.at_bottom);
                compose(snap, anchor, &self.editor, self.marked_text.as_deref())
            })
            .flatten();
        self.editor_frame.set(composed.as_ref().map(|c| c.frame));
        self.editor_caret
            .set(composed.as_ref().and_then(|c| c.cursor));
        composed
    }

    /// Typing at a prompt while scrolled back jumps to the bottom.
    fn reveal_prompt(&self) {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.viewport.at_bottom)
        {
            self.send(SessionCommand::ScrollToBottom);
        }
    }

    fn run_editor_action(
        &mut self,
        action: editor::Action,
        keystroke: &gpui::Keystroke,
        is_held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use editor::Action;
        match action {
            Action::Ignored => return,
            Action::Handled => self.reveal_prompt(),
            Action::Submit(cmd) => {
                self.pending_submit = Some(cmd.clone());
                self.send(SessionCommand::SubmitCommand(cmd));
            }
            Action::Complete { text, cursor_utf16 } => {
                self.reveal_prompt();
                self.send(SessionCommand::RequestCompletion { text, cursor_utf16 });
            }
            Action::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Action::Paste => self.paste_clipboard(window, cx),
            Action::PassThrough => {
                if let Some(input) = keys::key_down_input(keystroke, is_held) {
                    self.send(SessionCommand::Key(input));
                }
            }
            Action::ScrollPage(dir) => {
                let rows = self.grid.map_or(24, |g| g.rows as isize);
                self.send(SessionCommand::Scroll(dir * (rows - 1).max(1)));
            }
        }
        cx.notify();
        cx.stop_propagation();
        window.prevent_default();
    }

    fn on_editor_key(
        &mut self,
        code: KeyCode,
        mods: Modifiers,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plain = !mods.ctrl && !mods.alt && !mods.shift && !mods.super_key;
        // Escape first dismisses a terminal selection the editor does not own.
        if code == KeyCode::Escape
            && plain
            && self.modes().has_selection
            && self.editor.selection().is_none()
            && self.editor.popup().is_none()
        {
            self.send(SessionCommand::ClearSelection);
            cx.stop_propagation();
            return;
        }
        let action = self.editor.key(code, mods);
        self.run_editor_action(action, &event.keystroke, event.is_held, window, cx);
    }

    /// Grid position under `position`: fractional column and row.
    fn grid_point(&self, position: Point<Pixels>) -> Option<(f32, usize)> {
        let l = self.last_layout?;
        let local = position - l.origin;
        let col = f32::from(local.x) / f32::from(l.metrics.width);
        let row = (f32::from(local.y) / f32::from(l.metrics.height)).max(0.) as usize;
        Some((col.max(0.), row))
    }

    /// Editor caret offset for a pointer position; positions above the
    /// editor map to its start. `None` when the editor is not on screen.
    fn editor_offset_at(&self, position: Point<Pixels>, above_is_start: bool) -> Option<usize> {
        let frame = self.editor_frame.get()?;
        let (col, row) = self.grid_point(position)?;
        let layout = self.editor.layout();
        match frame.editor_row(row) {
            Some(r) => Some(layout.offset_at(r, col)),
            None if above_is_start => Some(0),
            None => None,
        }
    }

    /// Called by the element during prepaint with the grid that fits.
    pub(crate) fn set_layout(&mut self, grid: GridSize, layout: Layout) {
        self.last_layout = Some(layout);
        if self.grid == Some(grid) {
            return;
        }
        self.grid = Some(grid);
        self.layout_epoch += 1;
        tracing::debug!(
            cols = grid.cols,
            rows = grid.rows,
            width = f32::from(layout.bounds.size.width),
            height = f32::from(layout.bounds.size.height),
            epoch = self.layout_epoch,
            has_session = self.session.is_some(),
            "pane grid changed"
        );
        let cell_px = (
            (f32::from(layout.metrics.width) * layout.scale).round() as u32,
            (f32::from(layout.metrics.height) * layout.scale).round() as u32,
        );
        self.cell_px = cell_px;
        self.send(SessionCommand::Resize {
            size: grid,
            cell_px,
            layout_epoch: self.layout_epoch,
        });
    }

    /// Report focus changes (window activation + view focus) to the app.
    fn sync_focus(&mut self, window: &Window) {
        let focused = window.is_window_active() && self.focus_handle.is_focused(window);
        if self.reported_focus != Some(focused) && self.session.is_some() {
            self.reported_focus = Some(focused);
            self.send(SessionCommand::Focus(focused));
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let mods = keys::modifiers(k);
        if let Some(action) = Settings::get(cx)
            .keybindings
            .lookup_keystroke(k)
            .and_then(shortcut)
        {
            self.run_shortcut(action, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if self.editor_active() {
            if let Some(code) = keys::key_code(&k.key) {
                self.on_editor_key(code, mods, event, window, cx);
            }
            return;
        }
        // Escape with a selection only dismisses the selection.
        if k.key == "escape" && !mods.ctrl && !mods.alt && !mods.shift && self.modes().has_selection
        {
            self.send(SessionCommand::ClearSelection);
            cx.stop_propagation();
            return;
        }
        if let Some(input) = keys::key_down_input(k, event.is_held) {
            self.send(SessionCommand::Key(input));
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    /// Is there text to copy (in the editor or the terminal)?
    pub fn has_selection(&self) -> bool {
        (self.editor_active() && self.editor.selection().is_some()) || self.modes().has_selection
    }

    /// Copy the editor's selection, else the terminal's.
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        match self.editor.selected_text() {
            Some(text) if self.editor_active() => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            _ => self.send(SessionCommand::Copy {
                clear_selection: false,
            }),
        }
    }

    pub fn select_all(&mut self) {
        self.send(SessionCommand::SelectAll);
    }

    fn run_shortcut(&mut self, action: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.grid.map_or(24, |g| g.rows as isize);
        match action {
            Shortcut::Copy => self.copy(cx),
            Shortcut::Paste => self.paste_clipboard(window, cx),
            Shortcut::SelectAll => self.select_all(),
            Shortcut::ScrollPage(dir) => self.send(SessionCommand::Scroll(dir * (rows - 1).max(1))),
            Shortcut::ScrollLine(dir) => self.send(SessionCommand::Scroll(dir)),
        }
    }

    pub fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            tracing::debug!("paste: clipboard has no text");
            return;
        };
        if text.is_empty() {
            return;
        }
        tracing::debug!(bytes = text.len(), "paste");
        if self.editor_active() {
            // Nothing runs until Enter, so no confirmation is needed.
            self.editor.paste(&text);
            self.reveal_prompt();
            cx.notify();
            return;
        }
        if !paste_needs_confirmation(&text, self.modes().bracketed_paste) {
            self.send(SessionCommand::Paste(text));
            return;
        }
        if self.paste_prompt_open {
            return;
        }
        self.paste_prompt_open = true;
        let lines = text.lines().count();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Paste {lines} lines?"),
            Some(
                "The text contains line breaks. The shell may run each line as a \
                 separate command.",
            ),
            &["Paste", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let paste = matches!(answer.await, Ok(0));
            let _ = this.update(cx, |view, _| {
                view.paste_prompt_open = false;
                if paste {
                    view.send(SessionCommand::Paste(text));
                }
            });
        })
        .detach();
    }

    fn geometry(&self) -> Option<SurfaceGeometry> {
        let l = self.last_layout?;
        let dev = |p: Pixels| (f32::from(p) * l.scale).round().max(0.) as u32;
        Some(SurfaceGeometry {
            width: dev(l.bounds.size.width),
            height: dev(l.bounds.size.height),
            cell_width: self.cell_px.0.max(1),
            cell_height: self.cell_px.1.max(1),
            padding_left: dev(l.origin.x - l.bounds.origin.x),
            padding_top: dev(l.origin.y - l.bounds.origin.y),
        })
    }

    fn mouse_input(
        &self,
        kind: MouseKind,
        position: Point<Pixels>,
        modifiers: &gpui::Modifiers,
    ) -> Option<MouseInput> {
        let l = self.last_layout?;
        let local = position - l.bounds.origin;
        Some(MouseInput {
            kind,
            x: f32::from(local.x) * l.scale,
            y: f32::from(local.y) * l.scale,
            mods: Modifiers {
                shift: modifiers.shift,
                ctrl: modifiers.control,
                alt: modifiers.alt,
                super_key: modifiers.platform,
            },
            geometry: self.geometry()?,
            time: Instant::now(),
        })
    }

    pub(crate) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let Some(button) = map_button(event.button) else {
            return;
        };
        if button == MouseButton::Left
            && let Some(g) = self.scrollbar_geometry()
            && g.hit_test(event.position)
        {
            // Grab the thumb where it was pressed; a press on the track
            // centers the thumb there.
            let grab = if g.on_thumb(event.position) {
                event.position.y - g.thumb.origin.y
            } else {
                g.thumb.size.height / 2.
            };
            self.scrollbar_drag = Some(grab);
            self.scrollbar_row = None;
            self.scrollbar.dragging = true;
            self.pressed = Some(button);
            self.drag_scrollbar(event.position.y, grab);
            cx.notify();
            return;
        }
        let reporting = self.modes().mouse_tracking && !event.modifiers.shift;
        tracing::debug!(?button, reporting, modes = ?self.modes(), "mouse down");
        if self.editor_active() && button == MouseButton::Left {
            if let Some(offset) = self.editor_offset_at(event.position, false) {
                if self.modes().has_selection {
                    self.send(SessionCommand::ClearSelection);
                }
                match event.click_count {
                    2 => self.editor.select_word_at(offset),
                    n if n >= 3 => self.editor.select_all(),
                    _ => self.editor.click(offset, event.modifiers.shift),
                }
                self.editor_drag = true;
                self.pressed = Some(button);
                cx.notify();
                return;
            }
            // Selecting terminal text drops the editor's selection.
            if self.editor.selection().is_some() {
                self.editor.click(self.editor.cursor(), false);
                cx.notify();
            }
        }
        if button == MouseButton::Right && !reporting {
            // The workspace shows the menu (it owns the split actions).
            cx.emit(TerminalViewEvent::ContextMenu(event.position));
            return;
        }
        self.pressed = Some(button);
        if let Some(m) =
            self.mouse_input(MouseKind::Press(button), event.position, &event.modifiers)
        {
            self.send(SessionCommand::Mouse(m));
        }
    }

    pub(crate) fn mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(button) = map_button(event.button) else {
            return;
        };
        if self.pressed != Some(button) {
            return;
        }
        self.pressed = None;
        if self.scrollbar_drag.take().is_some() {
            self.scrollbar.dragging = false;
            self.show_scrollbar(cx);
            return;
        }
        if std::mem::take(&mut self.editor_drag) {
            return;
        }
        if let Some(m) =
            self.mouse_input(MouseKind::Release(button), event.position, &event.modifiers)
        {
            self.send(SessionCommand::Mouse(m));
        }
    }

    /// `hovered`: the pointer is over the terminal surface.
    pub(crate) fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(grab) = self.scrollbar_drag {
            self.drag_scrollbar(event.position.y, grab);
            return;
        }
        // Near the right edge the scrollbar appears and takes the pointer.
        let over_bar = self.pressed.is_none()
            && hovered
            && self
                .scrollbar_geometry()
                .is_some_and(|g| g.hit_test(event.position));
        if over_bar != self.scrollbar.hovered {
            self.scrollbar.hovered = over_bar;
            if over_bar {
                cx.notify();
            } else {
                self.show_scrollbar(cx);
            }
        }
        if over_bar {
            return;
        }
        if self.editor_drag {
            if let Some(offset) = self.editor_offset_at(event.position, true) {
                let before = self.editor.cursor();
                self.editor.drag_to(offset);
                if self.editor.cursor() != before {
                    cx.notify();
                }
            }
            return;
        }
        // Plain hover only matters when the application tracks motion.
        if self.pressed.is_none() && !(hovered && self.modes().mouse_tracking) {
            return;
        }
        let kind = MouseKind::Move { held: self.pressed };
        if let Some(m) = self.mouse_input(kind, event.position, &event.modifiers) {
            self.send(SessionCommand::Mouse(m));
        }
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.last_layout.map_or(px(16.), |l| l.metrics.height);
        let lines = match event.delta {
            ScrollDelta::Lines(p) => p.y,
            ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(line_height),
        } + self.scroll_remainder;
        let whole = lines.trunc();
        self.scroll_remainder = lines - whole;
        if whole != 0. {
            // Positive = wheel up. The worker decides between scrollback,
            // mouse reports and alternate-scroll arrow keys.
            if let Some(m) = self.mouse_input(
                MouseKind::Wheel(whole as i32),
                event.position,
                &event.modifiers,
            ) {
                self.send(SessionCommand::Mouse(m));
            }
            cx.stop_propagation();
        }
    }
}

/// Local path from a shell-reported directory: a `file://` URI (OSC 7) or a
/// plain path. `None` when it is not a directory on this machine.
fn parse_directory(raw: &str) -> Option<PathBuf> {
    let path = match raw.strip_prefix("file://") {
        Some(rest) => {
            // Skip the host; the path starts at the next slash.
            let decoded = percent_decode(&rest[rest.find('/')?..])?;
            // `/C:/Users` -> `C:/Users`.
            let b = decoded.as_bytes();
            if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
                decoded[1..].to_owned()
            } else {
                decoded
            }
        }
        None => raw.to_owned(),
    };
    let path = PathBuf::from(path);
    (path.is_absolute() && path.is_dir()).then_some(path)
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// Tab label. A title that is only the shell's executable path (what
/// PowerShell sets by default) says less than the directory, so the
/// directory wins over it, and the profile's name over both.
fn tab_label(title: Option<&str>, cwd: Option<&Path>, profile: &str) -> String {
    let is_exe_path = |t: &str| {
        let t = t.trim();
        t.to_ascii_lowercase().ends_with(".exe") && (t.contains('\\') || t.contains('/'))
    };
    if let Some(t) = title.filter(|t| !is_exe_path(t)) {
        return t.to_owned();
    }
    if let Some(dir) = cwd {
        return match dir.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => dir.display().to_string(),
        };
    }
    profile.to_owned()
}

fn map_button(b: gpui::MouseButton) -> Option<MouseButton> {
    match b {
        gpui::MouseButton::Left => Some(MouseButton::Left),
        gpui::MouseButton::Middle => Some(MouseButton::Middle),
        gpui::MouseButton::Right => Some(MouseButton::Right),
        _ => None,
    }
}

/// The chosen family if it is installed, else the first installed of
/// [`PREFERRED_FONTS`].
fn pick_font(window: &Window, chosen: Option<&str>) -> Font {
    let installed = window.text_system().all_font_names();
    let find = |name: &str| {
        installed
            .iter()
            .find(|n| n.eq_ignore_ascii_case(name))
            .cloned()
    };
    let family = chosen
        .and_then(|c| {
            let found = find(c);
            if found.is_none() {
                tracing::warn!(font = c, "font not installed; using the default");
            }
            found
        })
        .or_else(|| PREFERRED_FONTS.iter().find_map(|n| find(n)))
        .unwrap_or_else(|| "Consolas".to_owned());
    tracing::info!(family, "terminal font");
    let mut f = font(family);
    // Fallbacks for glyphs the primary font lacks (CJK, symbols, emoji).
    f.fallbacks = Some(FontFallbacks::from_fonts(vec![
        "Segoe UI Symbol".into(),
        "Segoe UI Emoji".into(),
        "Microsoft YaHei".into(),
        "Yu Gothic".into(),
        "Malgun Gothic".into(),
    ]));
    f
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = rgb_to_hsla(
            self.snapshot
                .as_ref()
                .map_or(self.palette.colors().background, |s| s.default_background),
        );
        // Cells on the default background are not painted, so the
        // wallpaper shows through them under a tint of that background.
        // The workspace draws the wallpaper once behind all split panes,
        // so it spans them instead of repeating in each.
        let tint = f32::from(
            Settings::get(cx)
                .appearance_for(&self.profile.id)
                .background_tint,
        ) / 100.;
        let has_wallpaper = Wallpaper::for_profile(cx, &self.profile.id).is_some();
        self.update_command_marks(cx);
        div()
            .relative()
            .size_full()
            .bg(if has_wallpaper { bg.opacity(tint) } else { bg })
            .track_focus(&self.focus_handle)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(TerminalElement::new(cx.entity()))
    }
}

/// Text / IME input. Committed text goes to the shell; composition text is
/// only displayed until committed.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.marked_text.clone()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .marked_text
            .as_ref()
            .map_or(0, |t| t.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if !text.is_empty() && self.editor_active() {
            self.editor.insert(text);
            self.reveal_prompt();
        } else if !text.is_empty() {
            self.send(SessionCommand::Text(text.to_owned()));
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let l = self.last_layout?;
        let m = l.metrics;
        let cursor = match self.editor_caret.get() {
            Some(c) if self.editor_active() => c,
            _ => self.snapshot.as_ref()?.cursor?,
        };
        Some(Bounds::new(
            l.origin
                + Point::new(
                    m.width * f32::from(cursor.col),
                    m.height * f32::from(cursor.row),
                ),
            Size::new(m.width, m.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc(chord: &str) -> Option<Shortcut> {
        let chord = crate::keybindings::KeyChord::parse(chord).unwrap();
        crate::keybindings::Keybindings::default()
            .lookup(chord)
            .and_then(shortcut)
    }

    #[test]
    fn ctrl_c_is_not_copy() {
        assert_eq!(sc("ctrl+c"), None);
        assert_eq!(sc("ctrl+shift+c"), Some(Shortcut::Copy));
        assert_eq!(sc("ctrl+insert"), Some(Shortcut::Copy));
    }

    #[test]
    fn paste_shortcuts() {
        assert_eq!(sc("ctrl+shift+v"), Some(Shortcut::Paste));
        assert_eq!(sc("shift+insert"), Some(Shortcut::Paste));
        assert_eq!(sc("ctrl+v"), None);
        // Window shortcuts are not the terminal's.
        assert_eq!(sc("ctrl+shift+t"), None);
    }

    #[test]
    fn directory_from_osc7_uri() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let shown = dir.display().to_string();
        let shown = shown.strip_prefix(r"\\?\").unwrap_or(&shown);
        let uri = format!(
            "file://host/{}",
            shown.replace('\\', "/").replace(' ', "%20")
        );
        assert_eq!(
            parse_directory(&uri).map(|p| p.canonicalize().unwrap()),
            Some(dir)
        );
        assert_eq!(parse_directory("file://host/Z:/does/not/exist"), None);
        assert_eq!(parse_directory("relative/path"), None);
        assert_eq!(percent_decode("a%20b"), Some("a b".into()));
        assert_eq!(percent_decode("a%2"), None);
    }

    #[test]
    fn tab_labels() {
        let exe = Some(r"C:\Program Files\PowerShell\7\pwsh.exe");
        let label = |title, cwd| tab_label(title, cwd, "PowerShell");
        assert_eq!(label(exe, None), "PowerShell");
        assert_eq!(label(exe, Some(Path::new(r"C:\Users\me"))), "me");
        assert_eq!(
            label(Some("vim notes.txt"), Some(Path::new(r"C:\x"))),
            "vim notes.txt"
        );
        assert_eq!(label(None, Some(Path::new(r"C:\"))), r"C:\");
        assert_eq!(label(None, None), "PowerShell");
        let cmd = Some(r"C:\WINDOWS\system32\cmd.exe");
        assert_eq!(tab_label(cmd, None, "Command Prompt"), "Command Prompt");
    }

    #[test]
    fn multiline_paste_confirmation() {
        assert!(!paste_needs_confirmation("ls", false));
        // A single trailing newline is one command, as typed.
        assert!(!paste_needs_confirmation("ls\r\n", false));
        assert!(paste_needs_confirmation("ls\nrm -r x", false));
        assert!(paste_needs_confirmation("a\r\nb\r\n", false));
        // Bracketed paste lets the shell treat it as one block.
        assert!(!paste_needs_confirmation("a\nb", true));
    }
}
