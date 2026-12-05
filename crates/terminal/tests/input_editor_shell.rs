//! Integration: the input-editor protocol against a real PowerShell through
//! ConPTY (prompt marker, submit, completion, typeahead, history).

#![cfg(windows)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use terminal_core::{
    CommandNames, Completions, EngineOptions, GridSize, SessionCommand, SessionEvent,
    SessionHandle, SessionOptions, SpawnSpec, find_executable,
};

const TIMEOUT: Duration = Duration::from_secs(30);

fn start() -> Option<SessionHandle> {
    let ps = find_executable("pwsh.exe").or_else(|| find_executable("powershell.exe"));
    let Some(ps) = ps else {
        eprintln!("no PowerShell found; skipping");
        return None;
    };
    let opts = SessionOptions {
        spawn: SpawnSpec::new(ps).arg("-NoLogo").arg("-NoProfile"),
        engine: EngineOptions {
            size: GridSize {
                cols: 100,
                rows: 30,
            },
            ..Default::default()
        },
        input_editor: true,
    };
    Some(SessionHandle::spawn(opts, Arc::new(|| {})).expect("spawn"))
}

fn screen(session: &SessionHandle) -> Vec<String> {
    session
        .latest_snapshot()
        .map(|s| s.text_lines())
        .unwrap_or_default()
}

/// Wait until the shell sits at an integrated prompt, collecting events.
fn wait_prompt(session: &SessionHandle, events: &mut Vec<SessionEvent>) {
    let deadline = Instant::now() + TIMEOUT;
    while Instant::now() < deadline {
        while let Some(e) = session.try_event() {
            events.push(e);
        }
        if session
            .latest_snapshot()
            .is_some_and(|s| s.modes.shell_prompt)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "no integrated prompt; screen:\n{}",
        screen(session).join("\n")
    );
}

fn wait_event<T>(
    session: &SessionHandle,
    events: &mut Vec<SessionEvent>,
    mut pick: impl FnMut(&SessionEvent) -> Option<T>,
) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(found) = events.iter().find_map(&mut pick) {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "event not received; got {events:?}; screen:\n{}",
            screen(session).join("\n")
        );
        while let Some(e) = session.try_event() {
            events.push(e);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_screen(session: &SessionHandle, pred: impl Fn(&[String]) -> bool) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let lines = screen(session);
        if pred(&lines) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "timed out; screen:\n{}",
            lines.join("\n")
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn submit_runs_commands_and_returns_to_prompt() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);
    wait_event(&session, &mut events, |e| match e {
        SessionEvent::ShellHistory(p) => Some(p.clone()),
        _ => None,
    });

    // Quotes, a semicolon, non-ASCII: nothing needs escaping.
    session.send(SessionCommand::SubmitCommand(
        "echo 'a;b' \"ü✓\"; 'x' + 'y'".into(),
    ));
    let lines = wait_screen(&session, |l| l.iter().any(|s| s.trim() == "xy"));
    // The command itself is echoed after the prompt, as if typed. (PSReadLine
    // draws characters outside the console's OEM code page as best-fit
    // substitutes, e.g. ✓ as V, so only the ASCII parts are compared.)
    assert!(
        lines
            .iter()
            .any(|s| s.contains("> echo 'a;b' \"") && s.ends_with("\"; 'x' + 'y'")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|s| s.trim() == "a;b"));
    assert!(lines.iter().any(|s| s.trim() == "ü✓"));
    wait_prompt(&session, &mut events);

    // An unfinished block is handed back; nothing runs.
    events.clear();
    session.send(SessionCommand::SubmitCommand("if ($true) {".into()));
    wait_event(&session, &mut events, |e| {
        matches!(e, SessionEvent::SubmitIncomplete).then_some(())
    });
    wait_prompt(&session, &mut events);
    assert!(!screen(&session).iter().any(|s| s.contains(">>")));

    // A multi-line command runs as one unit.
    session.send(SessionCommand::SubmitCommand(
        "if ($true) {\n  'multi' + 'line'\n}".into(),
    ));
    wait_screen(&session, |l| l.iter().any(|s| s.trim() == "multiline"));
    wait_prompt(&session, &mut events);
    session.shutdown(Duration::from_secs(5));
}

#[test]
fn prompt_reports_working_directory() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);
    let dir = std::env::temp_dir().join("terminal test dir");
    std::fs::create_dir_all(&dir).unwrap();
    events.clear();
    session.send(SessionCommand::SubmitCommand(format!(
        "Set-Location -LiteralPath '{}'",
        dir.display()
    )));
    // Spaces arrive percent-encoded in the OSC 7 file URI.
    let reported = wait_event(&session, &mut events, |e| match e {
        SessionEvent::DirectoryChanged(d) if d.contains("terminal%20test%20dir") => Some(d.clone()),
        _ => None,
    });
    assert!(reported.starts_with("file://localhost/"), "{reported}");
    session.shutdown(Duration::from_secs(5));
}

#[test]
fn completion_round_trip() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);
    let before = screen(&session);

    session.send(SessionCommand::RequestCompletion {
        text: "Get-ChildIt".into(),
        cursor_utf16: 11,
    });
    let c: Completions = wait_event(&session, &mut events, |e| match e {
        SessionEvent::Completions(c) => Some(c.clone()),
        _ => None,
    });
    assert_eq!((c.replacement_index, c.replacement_length), (0, 11));
    assert!(
        c.items
            .iter()
            .any(|i| i.text == "Get-ChildItem" && i.label == "Get-ChildItem"),
        "{c:?}"
    );

    // Still at the prompt, and the request left nothing on screen.
    assert!(session.latest_snapshot().unwrap().modes.shell_prompt);
    assert_eq!(screen(&session), before);
    session.shutdown(Duration::from_secs(5));
}

#[test]
fn typeahead_reaches_the_editor() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);

    session.send(SessionCommand::SubmitCommand(
        "Start-Sleep -Milliseconds 1500".into(),
    ));
    // Typed while the command runs: buffered by the console, then handed
    // to the editor by the Alt+3 request once the prompt is back.
    std::thread::sleep(Duration::from_millis(300));
    session.send(SessionCommand::Text("early".into()));
    let typed = wait_event(&session, &mut events, |e| match e {
        SessionEvent::Typeahead(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(typed, "early");
    wait_prompt(&session, &mut events);

    // Text that arrives while the editor owns the prompt is redirected too.
    events.clear();
    session.send(SessionCommand::Text("late".into()));
    let typed = wait_event(&session, &mut events, |e| match e {
        SessionEvent::Typeahead(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(typed, "late");
    session.shutdown(Duration::from_secs(5));
}

#[test]
fn command_names_come_from_the_shell() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);

    let has =
        |list: &CommandNames, name: &str| list.names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let request = |full: bool, events: &mut Vec<SessionEvent>| {
        events.clear();
        session.send(SessionCommand::RequestCommandNames { full });
        wait_event(&session, events, |e| match e {
            SessionEvent::CommandNames(c) => Some(c.clone()),
            _ => None,
        })
    };

    let full = request(true, &mut events);
    assert!(full.full);
    for name in ["Get-ChildItem", "ls", "%", "?", "prompt"] {
        assert!(has(&full, name), "{name} missing");
    }
    // Commands of modules that are not imported yet are listed too.
    assert!(has(&full, "Expand-Archive"));
    assert!(!has(&full, "asd"));
    assert!(
        full.path.to_ascii_lowercase().contains("system32"),
        "{}",
        full.path
    );
    assert!(full.pathext.to_ascii_uppercase().contains(".EXE"));
    // Nothing was echoed into the shell's own line.
    assert!(
        !screen(&session).iter().any(|l| l.contains("names")),
        "{:?}",
        screen(&session)
    );

    // What a command defines shows up in the next update.
    session.send(SessionCommand::SubmitCommand(
        "function Test-Mine { 'mine' }; Set-Alias tm Test-Mine; $env:PATH += ';C:\\added'".into(),
    ));
    wait_prompt_again(&session, &mut events);
    let update = request(false, &mut events);
    assert!(!update.full);
    for name in ["Test-Mine", "tm", "ls", "Get-ChildItem"] {
        assert!(has(&update, name), "{name} missing: {:?}", update.names);
    }
    assert!(update.path.ends_with(";C:\\added"), "{}", update.path);
}

/// Wait for the prompt that follows a submitted command.
fn wait_prompt_again(session: &SessionHandle, events: &mut Vec<SessionEvent>) {
    let deadline = Instant::now() + TIMEOUT;
    let mut left = false;
    while Instant::now() < deadline {
        while let Some(e) = session.try_event() {
            events.push(e);
        }
        let at = session
            .latest_snapshot()
            .is_some_and(|s| s.modes.shell_prompt);
        if !at {
            left = true;
        } else if left {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "no prompt after the command; screen:\n{}",
        screen(session).join("\n")
    );
}

/// Resizing a pane must change the width PowerShell formats output for,
/// also for commands submitted from the input editor.
#[test]
fn shell_sees_the_new_width_after_resize() {
    let Some(session) = start() else { return };
    let mut events = Vec::new();
    wait_prompt(&session, &mut events);

    for (epoch, cols) in [(1, 60u16), (2, 130)] {
        session.send(SessionCommand::Resize {
            size: GridSize { cols, rows: 30 },
            cell_px: (8, 16),
            layout_epoch: epoch,
        });
        // Past the PTY resize delay.
        std::thread::sleep(Duration::from_millis(600));
        let marker = format!("W{epoch}=");
        session.send(SessionCommand::SubmitCommand(format!(
            "'{}' + $Host.UI.RawUI.WindowSize.Width",
            marker
        )));
        let lines = wait_screen(&session, |l| {
            l.iter().any(|s| s.trim_start().starts_with(&marker))
        });
        let seen = lines
            .iter()
            .find_map(|s| s.trim_start().strip_prefix(&marker))
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(seen, cols.to_string(), "screen:\n{}", lines.join("\n"));
        wait_prompt(&session, &mut events);
    }
    session.shutdown(Duration::from_secs(5));
}
