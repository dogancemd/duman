//! Shell process spawning and blocking PTY I/O.
//!
//! This crate knows nothing about terminal emulation or UI. It spawns a child
//! process attached to a pseudo-terminal (ConPTY on Windows via
//! `portable-pty`) and moves raw bytes through dedicated blocking threads and
//! bounded channels so that a slow consumer applies backpressure instead of
//! dropping bytes.

mod resolve;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, bounded};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

pub use resolve::{find_executable, resolve_default_shell};

/// Size of a single read from the PTY.
const READ_CHUNK: usize = 64 * 1024;
/// Number of in-flight output chunks before the reader blocks (backpressure).
const OUTPUT_QUEUE: usize = 64;
/// Number of in-flight input writes before senders block.
const INPUT_QUEUE: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("executable not found: {0}")]
    ExecutableNotFound(String),
    #[error("failed to open pseudo-terminal: {0}")]
    Open(#[source] anyhow::Error),
    #[error("failed to spawn {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: anyhow::Error,
    },
    #[error("pty I/O setup failed: {0}")]
    Io(#[source] anyhow::Error),
    #[error("pty input channel closed")]
    Closed,
}

/// What to run inside the PTY. Arguments are passed structurally, never
/// concatenated into a shell command line.
#[derive(Clone, Debug)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
}

impl SpawnSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }
}

/// Grid size in cells plus optional pixel size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtyGridSize {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl From<PtyGridSize> for PtySize {
    fn from(s: PtyGridSize) -> Self {
        PtySize {
            rows: s.rows.max(1),
            cols: s.cols.max(1),
            pixel_width: s.pixel_width,
            pixel_height: s.pixel_height,
        }
    }
}

/// Output from the reader thread, in order.
#[derive(Debug)]
pub enum PtyOutput {
    Data(Vec<u8>),
    /// The PTY reached EOF or failed; no more data follows.
    Eof,
}

/// A running child process attached to a PTY.
///
/// Dropping this kills the child (if still running), closes the
/// pseudo-console and detaches the I/O threads; call [`Pty::shutdown`] to
/// also join them.
pub struct Pty {
    master: Option<Box<dyn MasterPty + Send>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    input_tx: Option<Sender<Vec<u8>>>,
    output_rx: Receiver<PtyOutput>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    exit_code: Option<u32>,
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec, size: PtyGridSize) -> Result<Self, PtyError> {
        let program = resolve::resolve_program(&spec.program)?;

        let system = native_pty_system();
        let pair = system.openpty(size.into()).map_err(PtyError::Open)?;

        let mut cmd = CommandBuilder::new(&program);
        cmd.args(&spec.args);
        if let Some(cwd) = &spec.cwd {
            cmd.cwd(cwd);
        } else if let Some(home) = std::env::var_os("USERPROFILE") {
            cmd.cwd(home);
        }
        // Advertise only what we actually implement. ConPTY itself sits in
        // between on Windows, so TERM mainly matters for WSL/ssh children.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|source| PtyError::Spawn {
                program: program.display().to_string(),
                source,
            })?;
        // The slave handle must be dropped after spawning so EOF is reported
        // when the child exits.
        drop(pair.slave);
        let killer = child.clone_killer();

        let reader_io = pair.master.try_clone_reader().map_err(PtyError::Io)?;
        let writer_io = pair.master.take_writer().map_err(PtyError::Io)?;

        let (output_tx, output_rx) = bounded(OUTPUT_QUEUE);
        let (input_tx, input_rx) = bounded::<Vec<u8>>(INPUT_QUEUE);

        let reader = std::thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || reader_loop(reader_io, output_tx))
            .map_err(|e| PtyError::Io(e.into()))?;
        let writer = std::thread::Builder::new()
            .name("pty-writer".into())
            .spawn(move || writer_loop(writer_io, input_rx))
            .map_err(|e| PtyError::Io(e.into()))?;

        tracing::info!(program = %program.display(), pid = ?child.process_id(), "spawned shell");

        Ok(Self {
            master: Some(pair.master),
            child,
            killer,
            input_tx: Some(input_tx),
            output_rx,
            reader: Some(reader),
            writer: Some(writer),
            exit_code: None,
        })
    }

    /// Receiver for ordered output chunks.
    pub fn output(&self) -> &Receiver<PtyOutput> {
        &self.output_rx
    }

    /// A cloneable sender for input bytes. Blocks when the queue is full.
    pub fn input(&self) -> Result<Sender<Vec<u8>>, PtyError> {
        self.input_tx.clone().ok_or(PtyError::Closed)
    }

    pub fn write(&self, bytes: Vec<u8>) -> Result<(), PtyError> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.input_tx
            .as_ref()
            .ok_or(PtyError::Closed)?
            .send(bytes)
            .map_err(|_| PtyError::Closed)
    }

    pub fn resize(&self, size: PtyGridSize) -> Result<(), PtyError> {
        if let Some(master) = &self.master {
            master.resize(size.into()).map_err(PtyError::Io)?;
        }
        Ok(())
    }

    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// Non-blocking exit check.
    pub fn try_wait(&mut self) -> Option<u32> {
        if self.exit_code.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exit_code = Some(status.exit_code());
        }
        self.exit_code
    }

    /// Kill the child (if running), close the pseudo-console and join the
    /// I/O threads. Closing the pseudo-console is what unblocks the reader.
    pub fn shutdown(mut self) -> Option<u32> {
        self.close();
        if let Some(h) = self.writer.take() {
            let _ = h.join();
        }
        if let Some(h) = self.reader.take() {
            let _ = h.join();
        }
        self.exit_code
    }

    fn close(&mut self) {
        if self.try_wait().is_none() {
            let _ = self.killer.kill();
            if let Ok(status) = self.child.wait() {
                self.exit_code = Some(status.exit_code());
            }
        }
        // Dropping the input sender lets the writer thread finish; dropping
        // the master closes the pseudo-console so the reader sees EOF.
        self.input_tx.take();
        self.master.take();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close();
        // Threads are detached here; `shutdown` joins them explicitly.
    }
}

fn reader_loop(mut io: Box<dyn Read + Send>, tx: Sender<PtyOutput>) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        match io.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if tx.send(PtyOutput::Data(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                tracing::debug!("pty read ended: {e}");
                break;
            }
        }
    }
    let _ = tx.send(PtyOutput::Eof);
}

fn writer_loop(mut io: Box<dyn Write + Send>, rx: Receiver<Vec<u8>>) {
    while let Ok(bytes) = rx.recv() {
        // write_all handles partial writes.
        if let Err(e) = io.write_all(&bytes).and_then(|()| io.flush()) {
            tracing::debug!("pty write ended: {e}");
            break;
        }
    }
}
