//! Startup timing: how long each step of launch takes, logged once per
//! process at `info` under the `startup` target (`RUST_LOG=startup=info`).
//!
//! Times count from the top of `main`; the OS loading the executable before
//! that is not included. App startup (window, first frame) and shell startup
//! (spawn to first prompt) are reported separately, since the shell's own
//! profile usually dominates.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

static START: OnceLock<Instant> = OnceLock::new();
static MARKS: [OnceLock<Duration>; Mark::COUNT] = [const { OnceLock::new() }; Mark::COUNT];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// GPUI finished initializing and called the app's `run` callback.
    AppReady,
    /// The platform window exists and its root view is being built. GPUI
    /// draws the first frame before `open_window` returns, so this is marked
    /// inside the build callback.
    WindowOpen,
    /// The first terminal frame was painted.
    FirstFrame,
    /// The first shell session is being spawned.
    ShellSpawn,
    /// The first snapshot of shell output reached the UI.
    FirstOutput,
    /// The integrated shell reported its first prompt (PowerShell only).
    FirstPrompt,
}

impl Mark {
    const COUNT: usize = 6;

    fn name(self) -> &'static str {
        match self {
            Mark::AppReady => "app_ready",
            Mark::WindowOpen => "window_open",
            Mark::FirstFrame => "first_frame",
            Mark::ShellSpawn => "shell_spawn",
            Mark::FirstOutput => "first_output",
            Mark::FirstPrompt => "first_prompt",
        }
    }

    /// The mark this step's own duration is measured from.
    fn since(self) -> Option<Mark> {
        match self {
            Mark::AppReady | Mark::ShellSpawn => None,
            Mark::WindowOpen => Some(Mark::AppReady),
            Mark::FirstFrame => Some(Mark::WindowOpen),
            Mark::FirstOutput | Mark::FirstPrompt => Some(Mark::ShellSpawn),
        }
    }
}

/// Start the clock. Call first thing in `main`.
pub fn begin() {
    START.get_or_init(Instant::now);
}

/// Record `mark` the first time it happens; later calls do nothing.
pub fn mark(mark: Mark) {
    let Some(start) = START.get() else { return };
    let slot = &MARKS[mark as usize];
    if slot.get().is_some() || slot.set(start.elapsed()).is_err() {
        return;
    }
    let at = *slot.get().expect("just set");
    let step = mark
        .since()
        .and_then(|m| MARKS[m as usize].get())
        .map(|prev| ms(at.saturating_sub(*prev)));
    match (mark.since(), step) {
        (Some(from), Some(step)) => tracing::info!(
            target: "startup",
            total_ms = ms(at),
            step_ms = step,
            from = from.name(),
            "{}",
            mark.name()
        ),
        _ => tracing::info!(target: "startup", total_ms = ms(at), "{}", mark.name()),
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 10_000.).round() / 10.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_tenths_of_a_millisecond() {
        assert_eq!(ms(Duration::from_micros(12_345)), 12.3);
        assert_eq!(ms(Duration::from_micros(12_370)), 12.4);
    }

    #[test]
    fn records_each_mark_once() {
        begin();
        mark(Mark::ShellSpawn);
        let first = *MARKS[Mark::ShellSpawn as usize].get().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        mark(Mark::ShellSpawn);
        assert_eq!(*MARKS[Mark::ShellSpawn as usize].get().unwrap(), first);
    }
}
