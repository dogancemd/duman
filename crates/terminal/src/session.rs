//! Session worker: one thread per terminal that exclusively owns the Ghostty
//! engine and serializes all mutations. The UI talks to it through
//! [`SessionHandle`] and never blocks on PTY I/O or engine work.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, select, unbounded};
use terminal_pty::{Pty, PtyGridSize, PtyOutput, SpawnSpec, find_executable};

use crate::engine::{AUTOSCROLL_INTERVAL, Engine, EngineOptions, TerminalEvent};
use crate::input::{KeyInput, MouseInput};
use crate::shell_integration::{
    self, CommandNames, Completions, Inbox, ShellMessage, ShellScanner, TYPEAHEAD_REQUEST,
};
use crate::snapshot::{ColorScheme, CursorShape, GridSize, RenderSnapshot};

/// Upper bound on PTY bytes processed before yielding to commands and
/// publishing a frame, so output floods cannot starve user input.
const BATCH_BYTES: usize = 256 * 1024;
/// Minimum interval between published snapshots while output streams in.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
const COMMAND_QUEUE: usize = 1024;
/// After the child exits, stop waiting for output once the PTY has been
/// idle this long...
const EXIT_DRAIN_IDLE: Duration = Duration::from_millis(100);
/// ...or after this much time in total.
const EXIT_DRAIN_MAX: Duration = Duration::from_secs(2);
/// How long the grid must keep one size before ConPTY is told about it.
/// Each ConPTY resize reflows its own buffer, and that reflow is lossy: a
/// colored word that ends exactly at the right edge at some width passed
/// through during a drag leaves its background on the rest of the row from
/// then on. Only the size the user settles on is sent.
const PTY_RESIZE_SETTLE: Duration = Duration::from_millis(150);

#[derive(Clone, Debug)]
pub enum SessionCommand {
    Key(KeyInput),
    Text(String),
    Paste(String),
    Resize {
        size: GridSize,
        cell_px: (u32, u32),
        layout_epoch: u64,
    },
    Scroll(isize),
    Mouse(MouseInput),
    /// Window focus changed (reported to the app if it enabled mode 1004).
    Focus(bool),
    /// Copy the selection; the text arrives as [`SessionEvent::CopyText`].
    Copy {
        clear_selection: bool,
    },
    ClearSelection,
    SelectAll,
    ScrollToBottom,
    /// Run a command typed in the input editor (ignored unless the shell is
    /// at an integrated prompt).
    SubmitCommand(String),
    /// Scroll so `row` (0 = top of scrollback) is the first visible row.
    ScrollTo(usize),
    /// Ask the shell for completions; the reply is
    /// [`SessionEvent::Completions`].
    RequestCompletion {
        text: String,
        cursor_utf16: usize,
    },
    /// Ask the shell for the command names it knows: all of them, or
    /// (`full: false`) only what a command can change. Ignored unless at an
    /// integrated prompt; the reply is [`SessionEvent::CommandNames`].
    RequestCommandNames {
        full: bool,
    },
    /// Replace the default colors (`None` = Ghostty's own).
    SetColors(Option<ColorScheme>),
    /// Change the default cursor shape and switch to it now.
    SetCursorShape(CursorShape),
    Close,
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    TitleChanged(String),
    DirectoryChanged(String),
    /// The integrated shell showed a new prompt: a command finished (or the
    /// shell started). Things a command may have changed, such as the git
    /// branch, can be re-read now.
    PromptShown,
    Bell,
    /// Selected text to place on the clipboard (reply to `Copy`).
    CopyText(String),
    /// The shell reported its history file (input editor history).
    ShellHistory(std::path::PathBuf),
    /// Text typed before the prompt appeared; belongs in the editor.
    Typeahead(String),
    Completions(Completions),
    /// Reply to `RequestCommandNames`.
    CommandNames(CommandNames),
    /// The submitted command is unfinished (open block). Nothing ran; the
    /// editor should get the text back and continue on a new line.
    SubmitIncomplete,
    ProcessExited(Option<u32>),
    /// The shell could not be started; the session is inert.
    SpawnFailed(String),
    Error(String),
}

#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub spawn: SpawnSpec,
    pub engine: EngineOptions,
    /// Inject the shell integration that lets the app's input editor own
    /// the prompt (PowerShell only; other shells are unaffected).
    pub input_editor: bool,
}

/// Latest-value slot for snapshots: intermediate frames may be skipped.
type SnapshotSlot = Arc<Mutex<Option<Arc<RenderSnapshot>>>>;

/// Called from the worker thread whenever a new snapshot or event is
/// available. Must be cheap and non-blocking.
pub type Notifier = Arc<dyn Fn() + Send + Sync>;

pub struct SessionHandle {
    commands: Sender<SessionCommand>,
    events: Receiver<SessionEvent>,
    latest: SnapshotSlot,
    worker: Option<JoinHandle<()>>,
}

impl SessionHandle {
    /// Start the worker, which creates the engine and spawns the shell on
    /// its own thread so the UI thread never blocks on ConPTY setup.
    ///
    /// A missing executable is reported synchronously; any later spawn
    /// failure arrives as [`SessionEvent::SpawnFailed`].
    pub fn spawn(opts: SessionOptions, notify: Notifier) -> anyhow::Result<Self> {
        let program = opts.spawn.program.to_string_lossy().into_owned();
        let resolved = find_executable(&program)
            .ok_or_else(|| anyhow::anyhow!("executable not found: {program}"))?;
        let mut spawn_spec = opts.spawn;
        spawn_spec.program = resolved;
        let (spawn_spec, inbox) = if opts.input_editor {
            shell_integration::with_integration(spawn_spec)
        } else {
            (spawn_spec, None)
        };

        let (cmd_tx, cmd_rx) = bounded(COMMAND_QUEUE);
        // Lifecycle events must never be dropped; volume is low.
        let (evt_tx, evt_rx) = unbounded();
        let latest: SnapshotSlot = Arc::new(Mutex::new(None));

        let worker_latest = latest.clone();
        let engine_opts = opts.engine;
        let worker = std::thread::Builder::new()
            .name("session-worker".into())
            .spawn(move || {
                let fail = |msg: String| {
                    tracing::error!("session start failed: {msg}");
                    let _ = evt_tx.send(SessionEvent::SpawnFailed(msg));
                    notify();
                };
                // The engine is created and dropped on this thread only.
                let engine = match Engine::new(engine_opts) {
                    Ok(e) => e,
                    Err(e) => return fail(e.to_string()),
                };
                let pty_size = pty_grid_size(engine_opts.size, engine_opts.cell_px);
                let pty = match Pty::spawn(&spawn_spec, pty_size) {
                    Ok(p) => p,
                    Err(e) => return fail(e.to_string()),
                };
                Worker {
                    engine,
                    pty: Some(pty),
                    pty_resize: ResizeDebounce::new(pty_size),
                    commands: cmd_rx,
                    events: evt_tx,
                    latest: worker_latest,
                    notify,
                    dirty: true,
                    last_frame: Instant::now() - FRAME_INTERVAL,
                    exited: false,
                    exit_pending: None,
                    last_autoscroll: Instant::now(),
                    scanner: ShellScanner::new(),
                    at_prompt: false,
                    inbox,
                }
                .run();
            })?;

        Ok(Self {
            commands: cmd_tx,
            events: evt_rx,
            latest,
            worker: Some(worker),
        })
    }

    /// Queue a command. Never blocks the caller; if the queue is full the
    /// command is rejected and logged (input is bounded by design).
    pub fn send(&self, cmd: SessionCommand) {
        if let Err(e) = self.commands.try_send(cmd) {
            tracing::warn!("session command dropped: {e}");
        }
    }

    pub fn latest_snapshot(&self) -> Option<Arc<RenderSnapshot>> {
        self.latest.lock().ok().and_then(|s| s.clone())
    }

    pub fn try_event(&self) -> Option<SessionEvent> {
        self.events.try_recv().ok()
    }

    /// Ask the worker to stop and wait up to `timeout` for it to finish.
    /// Returns false if the worker did not exit in time (it is detached).
    pub fn shutdown(mut self, timeout: Duration) -> bool {
        self.shutdown_inner(timeout)
    }

    fn shutdown_inner(&mut self, timeout: Duration) -> bool {
        let _ = self.commands.try_send(SessionCommand::Close);
        let Some(worker) = self.worker.take() else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        while !worker.is_finished() {
            if Instant::now() >= deadline {
                tracing::warn!("session worker did not stop within {timeout:?}");
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = worker.join();
        true
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        // Do not block the UI for long on drop.
        self.shutdown_inner(Duration::from_millis(500));
    }
}

struct Worker {
    engine: Engine,
    pty: Option<Pty>,
    /// Size changes not yet passed on to ConPTY.
    pty_resize: ResizeDebounce,
    commands: Receiver<SessionCommand>,
    events: Sender<SessionEvent>,
    latest: SnapshotSlot,
    notify: Notifier,
    dirty: bool,
    last_frame: Instant,
    exited: bool,
    /// Child exit observed; draining remaining output before reporting it.
    exit_pending: Option<(u32, Instant)>,
    last_autoscroll: Instant,
    scanner: ShellScanner,
    /// The integrated shell is idle at an empty prompt: the input editor
    /// owns input until a command is submitted.
    at_prompt: bool,
    /// Request file for the integrated shell; `None` without integration.
    inbox: Option<Inbox>,
}

impl Worker {
    fn run(mut self) {
        let output = self
            .pty
            .as_ref()
            .map(|p| p.output().clone())
            .expect("pty present at start");
        self.publish();

        loop {
            if self.exited {
                // No more output; keep serving commands (e.g. scrolling the
                // final screen) until the UI closes the session.
                match self.commands.recv() {
                    Ok(SessionCommand::Close) | Err(_) => break,
                    Ok(cmd) => {
                        self.handle_command(cmd);
                        if self.dirty {
                            self.publish();
                        }
                    }
                }
                continue;
            }

            let frame_due = self.last_frame + FRAME_INTERVAL;
            let mut timeout = if self.dirty {
                frame_due.saturating_duration_since(Instant::now())
            } else {
                Duration::from_millis(250)
            };
            if self.exit_pending.is_some() {
                timeout = timeout.min(EXIT_DRAIN_IDLE);
            }
            if self.engine.autoscroll_active() {
                timeout = timeout.min(
                    (self.last_autoscroll + AUTOSCROLL_INTERVAL)
                        .saturating_duration_since(Instant::now()),
                );
            }
            if let Some(due) = self.pty_resize.deadline() {
                timeout = timeout.min(due.saturating_duration_since(Instant::now()));
            }
            let mut got_output = false;

            select! {
                recv(self.commands) -> cmd => match cmd {
                    Ok(SessionCommand::Close) | Err(_) => break,
                    Ok(cmd) => self.handle_command(cmd),
                },
                recv(output) -> out => match out {
                    Ok(PtyOutput::Data(bytes)) => {
                        got_output = true;
                        self.feed(&bytes);
                        // Drain what is already queued, bounded per batch.
                        let mut budget = BATCH_BYTES.saturating_sub(bytes.len());
                        while budget > 0 {
                            match output.try_recv() {
                                Ok(PtyOutput::Data(more)) => {
                                    budget = budget.saturating_sub(more.len());
                                    self.feed(&more);
                                }
                                Ok(PtyOutput::Eof) => { self.on_eof(); break; }
                                Err(_) => break,
                            }
                        }
                    }
                    Ok(PtyOutput::Eof) | Err(_) => self.on_eof(),
                },
                default(timeout) => {}
            }

            self.check_exit(got_output);
            self.resize_pty_if_settled();
            self.autoscroll();
            if self.dirty && Instant::now() >= self.last_frame + FRAME_INTERVAL {
                self.publish();
            }
        }

        if let Some(pty) = self.pty.take() {
            let code = pty.shutdown();
            tracing::info!(?code, "session closed");
        }
    }

    fn resize_pty_if_settled(&mut self) {
        let Some(size) = self.pty_resize.take_due(Instant::now()) else {
            return;
        };
        tracing::debug!(
            pid = ?self.pty.as_ref().and_then(Pty::process_id),
            cols = size.cols,
            rows = size.rows,
            "pty resized"
        );
        if let Some(pty) = &self.pty
            && let Err(e) = pty.resize(size)
        {
            tracing::warn!("pty resize failed: {e}");
        }
    }

    /// Keep a selection drag scrolling while the pointer is past an edge.
    fn autoscroll(&mut self) {
        if !self.engine.autoscroll_active() || self.last_autoscroll.elapsed() < AUTOSCROLL_INTERVAL
        {
            return;
        }
        self.last_autoscroll = Instant::now();
        match self.engine.autoscroll_tick() {
            Ok(true) => self.redraw_now(),
            Ok(false) => {}
            Err(e) => tracing::debug!("autoscroll tick failed: {e}"),
        }
    }

    /// Mark dirty and let the next loop iteration publish immediately
    /// (user-driven changes should not wait for the frame throttle).
    fn redraw_now(&mut self) {
        self.dirty = true;
        self.last_frame = Instant::now() - FRAME_INTERVAL;
    }

    /// Typing replaces the selection highlight, as in other terminals.
    fn clear_selection_for_input(&mut self) -> anyhow::Result<()> {
        if self.engine.clear_selection()? {
            self.dirty = true;
        }
        Ok(())
    }

    fn on_shell_message(&mut self, message: ShellMessage) {
        let event = match message {
            ShellMessage::Prompt => {
                self.at_prompt = true;
                self.dirty = true;
                // Anything typed while the last command ran is now in the
                // shell's line editor; move it into ours.
                self.write_pty(TYPEAHEAD_REQUEST.to_vec());
                SessionEvent::PromptShown
            }
            ShellMessage::History(path) => SessionEvent::ShellHistory(path),
            ShellMessage::Typeahead(text) if text.is_empty() => return,
            ShellMessage::Typeahead(text) => SessionEvent::Typeahead(text),
            ShellMessage::Completions(c) => SessionEvent::Completions(c),
            ShellMessage::CommandNames => match self.inbox.as_ref().map(Inbox::read_names) {
                Some(Ok(names)) => SessionEvent::CommandNames(names),
                Some(Err(e)) => {
                    tracing::warn!("reading command names failed: {e}");
                    return;
                }
                None => return,
            },
            ShellMessage::Incomplete => {
                self.at_prompt = true;
                self.dirty = true;
                SessionEvent::SubmitIncomplete
            }
        };
        let _ = self.events.send(event);
        (self.notify)();
    }

    fn feed(&mut self, bytes: &[u8]) {
        // Feed up to each integration message before acting on it, so state
        // such as the cursor position matches the moment it was sent.
        let mut start = 0;
        for (end, message) in self.scanner.scan(bytes) {
            self.engine.write(&bytes[start..end]);
            start = end;
            self.on_shell_message(message);
        }
        self.engine.write(&bytes[start..]);
        self.dirty = true;
        self.flush_replies();
        self.forward_events();
    }

    fn flush_replies(&mut self) {
        let replies = self.engine.take_replies();
        if !replies.is_empty() {
            self.write_pty(replies);
        }
    }

    fn forward_events(&mut self) {
        let mut any = false;
        for e in self.engine.drain_events() {
            any = true;
            let _ = self.events.send(match e {
                TerminalEvent::TitleChanged(t) => SessionEvent::TitleChanged(t),
                TerminalEvent::DirectoryChanged(d) => SessionEvent::DirectoryChanged(d),
                TerminalEvent::Bell => SessionEvent::Bell,
            });
        }
        if any {
            (self.notify)();
        }
    }

    fn write_pty(&mut self, bytes: Vec<u8>) {
        if self.exited || bytes.is_empty() {
            return;
        }
        if let Some(pty) = &self.pty
            && pty.write(bytes).is_err()
        {
            tracing::debug!("pty writer closed");
        }
    }

    fn handle_command(&mut self, cmd: SessionCommand) {
        let result: anyhow::Result<()> = (|| {
            match cmd {
                SessionCommand::Key(key) => {
                    let bytes = self.engine.encode_key(&key)?;
                    if !bytes.is_empty() {
                        self.clear_selection_for_input()?;
                        self.engine.scroll_to_bottom()?;
                        self.dirty = true;
                        self.write_pty(bytes);
                    }
                }
                // Text sent before the UI saw the prompt snapshot belongs in
                // the input editor, not in the shell's own line editor.
                SessionCommand::Text(text) | SessionCommand::Paste(text) if self.at_prompt => {
                    let _ = self.events.send(SessionEvent::Typeahead(text));
                    (self.notify)();
                }
                SessionCommand::Text(text) => {
                    self.clear_selection_for_input()?;
                    self.engine.scroll_to_bottom()?;
                    self.dirty = true;
                    let bytes = self.engine.encode_text(&text);
                    self.write_pty(bytes);
                }
                SessionCommand::Paste(text) => {
                    self.clear_selection_for_input()?;
                    self.engine.scroll_to_bottom()?;
                    self.dirty = true;
                    let bytes = self.engine.encode_paste(&text)?;
                    self.write_pty(bytes);
                }
                SessionCommand::Resize {
                    size,
                    cell_px,
                    layout_epoch,
                } => {
                    let size = size.clamped();
                    tracing::debug!(
                        pid = ?self.pty.as_ref().and_then(Pty::process_id),
                        cols = size.cols,
                        rows = size.rows,
                        layout_epoch,
                        "engine resize"
                    );
                    // The engine follows every frame so drawing stays right;
                    // ConPTY only gets the size once it settles (see
                    // `PTY_RESIZE_SETTLE`). Both happen on this thread, so the
                    // child never sees a size the engine has not applied.
                    self.engine.resize(size, cell_px, layout_epoch)?;
                    self.pty_resize
                        .request(pty_grid_size(size, cell_px), Instant::now());
                    self.flush_replies();
                    self.dirty = true;
                    // Resizes should show immediately.
                    self.last_frame = Instant::now() - FRAME_INTERVAL;
                }
                SessionCommand::Scroll(lines) => {
                    self.engine.scroll(lines)?;
                    self.redraw_now();
                }
                SessionCommand::Mouse(m) => {
                    let out = self.engine.mouse(&m)?;
                    if out.redraw {
                        self.redraw_now();
                    }
                    // At an integrated prompt the app's editor owns the cursor;
                    // click-to-move arrows would only reach the hidden shell buffer.
                    if !self.at_prompt {
                        self.write_pty(out.pty);
                    }
                }
                SessionCommand::Focus(focused) => {
                    let bytes = self.engine.encode_focus(focused)?;
                    self.write_pty(bytes);
                }
                SessionCommand::Copy { clear_selection } => {
                    if let Some(text) = self.engine.selection_text()?
                        && !text.is_empty()
                    {
                        let _ = self.events.send(SessionEvent::CopyText(text));
                        (self.notify)();
                    }
                    if clear_selection && self.engine.clear_selection()? {
                        self.redraw_now();
                    }
                }
                SessionCommand::ClearSelection => {
                    if self.engine.clear_selection()? {
                        self.redraw_now();
                    }
                }
                SessionCommand::SelectAll => {
                    self.engine.select_all()?;
                    self.redraw_now();
                }
                SessionCommand::ScrollTo(row) => {
                    self.engine.scroll_to_row(row)?;
                    self.redraw_now();
                }
                SessionCommand::ScrollToBottom => {
                    self.engine.scroll_to_bottom()?;
                    self.redraw_now();
                }
                SessionCommand::SubmitCommand(command) => {
                    if !self.at_prompt {
                        tracing::warn!("command submitted while the shell is busy; dropped");
                        return Ok(());
                    }
                    let Some(inbox) = &self.inbox else {
                        return Ok(());
                    };
                    let key = inbox.submit(&command)?;
                    self.at_prompt = false;
                    self.engine.clear_selection()?;
                    self.engine.scroll_to_bottom()?;
                    self.write_pty(key.to_vec());
                    self.redraw_now();
                }
                SessionCommand::RequestCompletion { text, cursor_utf16 } => {
                    if self.at_prompt
                        && let Some(inbox) = &self.inbox
                    {
                        let key = inbox.complete(&text, cursor_utf16)?;
                        self.write_pty(key.to_vec());
                    }
                }
                SessionCommand::RequestCommandNames { full } => {
                    if self.at_prompt
                        && let Some(inbox) = &self.inbox
                    {
                        let key = inbox.request_names(full)?;
                        self.write_pty(key.to_vec());
                    }
                }
                SessionCommand::SetColors(scheme) => {
                    self.engine.set_colors(scheme.as_ref())?;
                    self.redraw_now();
                }
                SessionCommand::SetCursorShape(shape) => {
                    self.engine.set_default_cursor_shape(shape)?;
                    self.redraw_now();
                }
                SessionCommand::Close => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            tracing::warn!("session command failed: {e:#}");
            let _ = self.events.send(SessionEvent::Error(e.to_string()));
            (self.notify)();
        }
    }

    fn on_eof(&mut self) {
        if self.exited {
            return;
        }
        // Give the OS a moment to make the exit status observable.
        let mut code = None;
        if let Some(pty) = self.pty.as_mut() {
            for _ in 0..20 {
                code = pty.try_wait();
                if code.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.mark_exited(code);
    }

    fn check_exit(&mut self, got_output: bool) {
        if self.exited {
            return;
        }
        // ConPTY may not report EOF until the pseudo-console is closed, so
        // poll the child as well. Output rendered just before the exit can
        // still be in flight, so keep draining until the pipe goes idle.
        match self.exit_pending {
            None => {
                if let Some(code) = self.pty.as_mut().and_then(Pty::try_wait) {
                    self.exit_pending = Some((code, Instant::now()));
                }
            }
            Some((code, since)) => {
                if !got_output || since.elapsed() >= EXIT_DRAIN_MAX {
                    self.mark_exited(Some(code));
                }
            }
        }
    }

    fn mark_exited(&mut self, code: Option<u32>) {
        self.exited = true;
        tracing::info!(?code, "shell exited");
        let _ = self.events.send(SessionEvent::ProcessExited(code));
        self.publish();
    }

    fn publish(&mut self) {
        match self.engine.snapshot() {
            Ok(mut snap) => {
                snap.modes.shell_prompt = self.at_prompt;
                if let Ok(mut slot) = self.latest.lock() {
                    *slot = Some(Arc::new(snap));
                }
            }
            Err(e) => {
                tracing::warn!("snapshot failed: {e}");
                let _ = self.events.send(SessionEvent::Error(e.to_string()));
            }
        }
        self.dirty = false;
        self.last_frame = Instant::now();
        (self.notify)();
    }
}

fn clamp_u16(v: u32) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

fn pty_grid_size(size: GridSize, cell_px: (u32, u32)) -> PtyGridSize {
    let size = size.clamped();
    PtyGridSize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: clamp_u16(u32::from(size.cols) * cell_px.0),
        pixel_height: clamp_u16(u32::from(size.rows) * cell_px.1),
    }
}

/// Holds a PTY size back until it has stayed the same for
/// [`PTY_RESIZE_SETTLE`], so a drag reaches ConPTY as one resize.
#[derive(Debug)]
struct ResizeDebounce {
    /// What ConPTY was last told.
    applied: PtyGridSize,
    /// Latest requested size and when it was requested.
    pending: Option<(PtyGridSize, Instant)>,
}

impl ResizeDebounce {
    fn new(applied: PtyGridSize) -> Self {
        Self {
            applied,
            pending: None,
        }
    }

    fn request(&mut self, size: PtyGridSize, now: Instant) {
        // Back where ConPTY already is (a drag that returned): nothing to send.
        self.pending = (size != self.applied).then_some((size, now));
    }

    fn deadline(&self) -> Option<Instant> {
        self.pending.map(|(_, at)| at + PTY_RESIZE_SETTLE)
    }

    /// The size to send now, if it has settled.
    fn take_due(&mut self, now: Instant) -> Option<PtyGridSize> {
        let (size, at) = self.pending?;
        if now < at + PTY_RESIZE_SETTLE {
            return None;
        }
        self.pending = None;
        self.applied = size;
        Some(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(n: u16) -> PtyGridSize {
        pty_grid_size(GridSize { cols: n, rows: 40 }, (8, 16))
    }

    #[test]
    fn drag_reaches_the_pty_as_one_resize() {
        let t0 = Instant::now();
        let mut d = ResizeDebounce::new(cols(158));
        let frame = Duration::from_millis(16);
        let mut now = t0;
        let mut sent = Vec::new();
        for n in (40..158).rev().step_by(5).chain([39]) {
            d.request(cols(n), now);
            sent.extend(d.take_due(now));
            now += frame;
        }
        assert!(sent.is_empty(), "sent mid-drag: {sent:?}");
        assert_eq!(d.take_due(now), None, "not settled yet");
        assert_eq!(d.take_due(now + PTY_RESIZE_SETTLE), Some(cols(39)));
        assert_eq!(d.take_due(now + PTY_RESIZE_SETTLE * 2), None, "sent once");
    }

    #[test]
    fn returning_to_the_applied_size_sends_nothing() {
        let t0 = Instant::now();
        let mut d = ResizeDebounce::new(cols(80));
        d.request(cols(60), t0);
        d.request(cols(80), t0);
        assert_eq!(d.deadline(), None);
        assert_eq!(d.take_due(t0 + PTY_RESIZE_SETTLE), None);
    }

    #[test]
    fn deadline_moves_with_each_request() {
        let t0 = Instant::now();
        let mut d = ResizeDebounce::new(cols(80));
        d.request(cols(70), t0);
        let later = t0 + Duration::from_millis(100);
        d.request(cols(60), later);
        assert_eq!(d.deadline(), Some(later + PTY_RESIZE_SETTLE));
        assert_eq!(d.take_due(t0 + PTY_RESIZE_SETTLE), None);
    }
}
