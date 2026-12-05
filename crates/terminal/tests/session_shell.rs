//! Integration: real shell -> ConPTY -> Ghostty -> owned snapshot, driven
//! through the session worker exactly as the UI drives it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use terminal_core::{
    EngineOptions, GridSize, KeyCode, KeyInput, Modifiers, MouseButton, MouseInput, MouseKind,
    SessionCommand, SessionEvent, SessionHandle, SessionOptions, SpawnSpec, SurfaceGeometry,
    find_executable,
};

fn wait_for(
    session: &SessionHandle,
    timeout: Duration,
    pred: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let deadline = Instant::now() + timeout;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        if let Some(s) = session.latest_snapshot() {
            last = s.text_lines();
            if pred(&last) {
                return last;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out; last screen:\n{}", last.join("\n"));
}

fn opts(spawn: SpawnSpec) -> SessionOptions {
    SessionOptions {
        spawn,
        input_editor: false,
        engine: EngineOptions {
            size: GridSize {
                cols: 100,
                rows: 30,
            },
            ..Default::default()
        },
    }
}

fn type_line(session: &SessionHandle, line: &str) {
    session.send(SessionCommand::Text(line.into()));
    session.send(SessionCommand::Key(KeyInput::new(
        KeyCode::Enter,
        Modifiers::default(),
    )));
}

#[cfg(windows)]
#[test]
fn powershell_echo_and_arithmetic() {
    let Some(ps) = find_executable("pwsh.exe").or_else(|| find_executable("powershell.exe")) else {
        eprintln!("no PowerShell found; skipping");
        return;
    };
    let spawn = SpawnSpec::new(ps).arg("-NoLogo").arg("-NoProfile");
    let session = SessionHandle::spawn(opts(spawn), Arc::new(|| {})).expect("spawn");

    wait_for(&session, Duration::from_secs(30), |l| {
        l.iter().any(|s| s.contains("PS "))
    });
    type_line(&session, "echo hello");
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.trim() == "hello")
    });
    type_line(&session, "2 + 2");
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.trim() == "4")
    });

    session.send(SessionCommand::Resize {
        size: GridSize { cols: 60, rows: 20 },
        cell_px: (8, 16),
        layout_epoch: 1,
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = session.latest_snapshot().unwrap();
        if s.layout_epoch == 1 {
            assert_eq!(s.size, GridSize { cols: 60, rows: 20 });
            break;
        }
        assert!(Instant::now() < deadline, "resize not applied");
        std::thread::sleep(Duration::from_millis(20));
    }

    let started = Instant::now();
    assert!(session.shutdown(Duration::from_secs(10)), "shutdown hung");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[cfg(windows)]
#[test]
fn shell_exit_reports_process_exited() {
    let cmd = find_executable("cmd.exe").expect("cmd.exe");
    let spawn = SpawnSpec::new(cmd)
        .arg("/d")
        .arg("/c")
        .arg("echo bye& exit 3");
    let session = SessionHandle::spawn(opts(spawn), Arc::new(|| {})).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut exit = None;
    while Instant::now() < deadline && exit.is_none() {
        while let Some(ev) = session.try_event() {
            if let SessionEvent::ProcessExited(code) = ev {
                exit = Some(code);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(exit, Some(Some(3)));
    assert!(session.latest_snapshot().unwrap().contains_text("bye"));
    assert!(session.shutdown(Duration::from_secs(10)));
}

#[cfg(windows)]
#[test]
fn output_flood_stays_responsive_and_bounded() {
    let cmd = find_executable("cmd.exe").expect("cmd.exe");
    // ~2 MB of output.
    let spawn = SpawnSpec::new(cmd)
        .arg("/d")
        .arg("/q")
        .arg("/k")
        .arg("for /L %i in (1,1,20000) do @echo flood-line-%i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
    let session = SessionHandle::spawn(opts(spawn), Arc::new(|| {})).expect("spawn");
    wait_for(&session, Duration::from_secs(120), |l| {
        l.iter().any(|s| s.starts_with("flood-line-20000-"))
    });
    // Input is still processed after the flood.
    // `^` is consumed by cmd, so "afterflood" only appears in the output,
    // not in the echoed input line.
    type_line(&session, "echo after^flood");
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.trim() == "afterflood")
    });
    assert!(session.shutdown(Duration::from_secs(10)));
}

#[test]
fn missing_shell_fails_synchronously() {
    let spawn = SpawnSpec::new("no-such-shell-binary-xyz");
    assert!(SessionHandle::spawn(opts(spawn), Arc::new(|| {})).is_err());
}

/// Paste goes through the same path as right-click and Ctrl+Shift+V.
#[cfg(windows)]
#[test]
fn powershell_receives_paste() {
    let Some(ps) = find_executable("pwsh.exe").or_else(|| find_executable("powershell.exe")) else {
        eprintln!("no PowerShell found; skipping");
        return;
    };
    let spawn = SpawnSpec::new(ps).arg("-NoLogo").arg("-NoProfile");
    let session = SessionHandle::spawn(opts(spawn), Arc::new(|| {})).expect("spawn");
    wait_for(&session, Duration::from_secs(30), |l| {
        l.iter().any(|s| s.contains("PS "))
    });
    session.send(SessionCommand::Paste("echo pasted^marker".into()));
    // The pasted text appears at the prompt before Enter is pressed.
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.contains("echo pasted^marker"))
    });
    session.send(SessionCommand::Key(KeyInput::new(
        KeyCode::Enter,
        Modifiers::default(),
    )));
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.trim() == "pasted^marker")
    });
    session.shutdown(Duration::from_secs(5));
}

/// Clicking inside the typed command moves PSReadLine's cursor there.
#[cfg(windows)]
#[test]
fn powershell_click_moves_cursor() {
    let Some(ps) = find_executable("pwsh.exe").or_else(|| find_executable("powershell.exe")) else {
        eprintln!("no PowerShell found; skipping");
        return;
    };
    let spawn = SpawnSpec::new(ps).arg("-NoLogo").arg("-NoProfile");
    let session = SessionHandle::spawn(opts(spawn), Arc::new(|| {})).expect("spawn");
    wait_for(&session, Duration::from_secs(30), |l| {
        l.iter().any(|s| s.contains("PS "))
    });
    session.send(SessionCommand::Text("echo world".into()));
    let lines = wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.contains("echo world"))
    });
    let row = lines.iter().position(|s| s.contains("echo world")).unwrap();
    let col = lines[row].find("world").unwrap();

    let geometry = SurfaceGeometry {
        width: 1000,
        height: 600,
        cell_width: 10,
        cell_height: 20,
        padding_left: 0,
        padding_top: 0,
    };
    let t = Instant::now();
    for (kind, ms) in [
        (MouseKind::Press(MouseButton::Left), 0),
        (MouseKind::Release(MouseButton::Left), 10),
    ] {
        session.send(SessionCommand::Mouse(MouseInput {
            kind,
            x: col as f32 * 10. + 5.,
            y: row as f32 * 20. + 10.,
            mods: Modifiers::default(),
            geometry,
            time: t + Duration::from_millis(ms),
        }));
    }
    session.send(SessionCommand::Text("hello ".into()));
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.contains("echo hello world"))
    });
    session.send(SessionCommand::Key(KeyInput::new(
        KeyCode::Enter,
        Modifiers::default(),
    )));
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.trim() == "hello")
    });
    session.shutdown(Duration::from_secs(5));
}

/// A divider drag passes through many widths. ConPTY's own reflow leaves a
/// directory's blue background on the rest of its row if, at one of those
/// widths, the name ended exactly at the right edge. The session must only
/// tell ConPTY the final width, so no row gets a background past its text.
#[cfg(windows)]
#[test]
fn divider_drag_does_not_smear_backgrounds() {
    let Some(ps) = find_executable("pwsh.exe") else {
        eprintln!("needs PowerShell 7 (colored directory names); skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("resize-smear-{}", std::process::id()));
    for name in [
        "Favorites",
        "OpenVPN",
        "Pictures",
        "RiderProjects",
        "Saved Games",
    ] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }

    let spawn = SpawnSpec::new(ps).arg("-NoLogo").arg("-NoProfile");
    let mut options = opts(spawn);
    options.engine.size = GridSize {
        cols: 158,
        rows: 30,
    };
    options.engine.cell_px = (8, 16);
    let session = SessionHandle::spawn(options, Arc::new(|| {})).expect("spawn");
    wait_for(&session, Duration::from_secs(30), |l| {
        l.iter().any(|s| s.contains("PS "))
    });
    type_line(&session, &format!("Get-ChildItem '{}'", dir.display()));
    wait_for(&session, Duration::from_secs(20), |l| {
        l.iter().any(|s| s.contains("Saved Games"))
    });

    // Every width from 158 down to 39, one per frame.
    let mut epoch = 0;
    for cols in (39..158).rev() {
        epoch += 1;
        session.send(SessionCommand::Resize {
            size: GridSize { cols, rows: 30 },
            cell_px: (8, 16),
            layout_epoch: epoch,
        });
        std::thread::sleep(Duration::from_millis(16));
    }
    // Let ConPTY get the final size and finish its repaint.
    std::thread::sleep(Duration::from_secs(2));

    let snap = session.latest_snapshot().unwrap();
    assert_eq!(snap.layout_epoch, epoch);
    for line in &snap.lines {
        let text_end = line
            .cells
            .iter()
            .rposition(|c| !c.text.trim().is_empty())
            .map_or(0, |i| i + 1);
        let painted_past_text = line.cells[text_end..]
            .iter()
            .any(|c| c.background.is_some());
        assert!(
            !painted_past_text,
            "background past the text on {:?}\nscreen:\n{}",
            line.text(),
            snap.text_lines().join("\n")
        );
    }

    assert!(session.shutdown(Duration::from_secs(10)), "shutdown hung");
    let _ = std::fs::remove_dir_all(&dir);
}
