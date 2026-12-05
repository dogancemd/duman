//! Real shell spawn through the native PTY (ConPTY on Windows).

use std::time::{Duration, Instant};

use terminal_pty::{Pty, PtyGridSize, PtyOutput, SpawnSpec, find_executable};

/// portable-pty creates the pseudo-console with PSEUDOCONSOLE_INHERIT_CURSOR,
/// so conhost asks for the cursor position (DSR, `ESC [6n`) and stalls the
/// child until it gets an answer. A real terminal answers via its emulator;
/// these raw tests answer directly.
const DSR: &[u8] = b"[6n";

fn answer_dsr(pty: &Pty, chunk: &[u8]) {
    if chunk.windows(DSR.len()).any(|w| w == DSR) {
        pty.write(b"[1;1R".to_vec()).unwrap();
    }
}

const SIZE: PtyGridSize = PtyGridSize {
    cols: 80,
    rows: 24,
    pixel_width: 0,
    pixel_height: 0,
};

fn read_until(pty: &Pty, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    while Instant::now() < deadline {
        match pty.output().recv_timeout(Duration::from_millis(100)) {
            Ok(PtyOutput::Data(d)) => {
                answer_dsr(pty, &d);
                out.extend_from_slice(&d);
                if String::from_utf8_lossy(&out).contains(needle) {
                    break;
                }
            }
            Ok(PtyOutput::Eof) => break,
            Err(_) => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(windows)]
#[test]
fn cmd_echo_marker_roundtrip() {
    let cmd = find_executable("cmd.exe").expect("cmd.exe on PATH");
    let spec = SpawnSpec::new(cmd).arg("/d").arg("/q").arg("/k");
    let pty = Pty::spawn(&spec, SIZE).expect("spawn cmd");
    // `^` is consumed by cmd, so the marker only appears in the output, not
    // in the echoed input line.
    pty.write(b"echo MARK^ER_42\r".to_vec()).unwrap();
    let out = read_until(&pty, "MARKER_42", Duration::from_secs(15));
    assert!(out.contains("MARKER_42"), "output was: {out:?}");
    pty.resize(PtyGridSize {
        cols: 100,
        rows: 30,
        ..SIZE
    })
    .unwrap();
    let started = Instant::now();
    pty.shutdown();
    assert!(started.elapsed() < Duration::from_secs(10), "shutdown hung");
}

#[cfg(windows)]
#[test]
fn child_exit_is_observed() {
    let cmd = find_executable("cmd.exe").expect("cmd.exe on PATH");
    let spec = SpawnSpec::new(cmd).arg("/d").arg("/c").arg("exit 7");
    let mut pty = Pty::spawn(&spec, SIZE).expect("spawn cmd");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut code = None;
    while Instant::now() < deadline && code.is_none() {
        // Drain output so ConPTY never blocks on a full pipe.
        if let Ok(PtyOutput::Data(d)) = pty.output().recv_timeout(Duration::from_millis(50)) {
            answer_dsr(&pty, &d);
        }
        code = pty.try_wait();
    }
    assert_eq!(code, Some(7));
    pty.shutdown();
}

#[test]
fn repeated_spawn_and_close() {
    let spec = terminal_pty::resolve_default_shell();
    for _ in 0..5 {
        let pty = Pty::spawn(&spec, SIZE).expect("spawn default shell");
        let started = Instant::now();
        pty.shutdown();
        assert!(started.elapsed() < Duration::from_secs(10), "shutdown hung");
    }
}

#[test]
fn missing_program_is_an_error() {
    let spec = SpawnSpec::new("no-such-shell-binary-xyz");
    assert!(Pty::spawn(&spec, SIZE).is_err());
}
