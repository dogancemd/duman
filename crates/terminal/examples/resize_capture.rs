//! Diagnostic: capture what ConPTY sends when a pane is resized.
//!
//! Runs PowerShell through the real PTY + engine, lists a directory at one
//! width, resizes to another, and writes for each phase:
//! - `<phase>.raw`      the exact bytes ConPTY sent
//! - `<phase>.esc.txt`  the same bytes with escapes made readable
//! - `<phase>.screen.txt` the engine's screen afterwards; a `^` marker row
//!   under a line shows cells painted with a non-default background
//!
//! Usage: cargo run -p terminal-core --example resize_capture -- <out_dir> [from_cols] [to_cols] [rows]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use terminal_core::{CursorShape, Engine, EngineOptions, GridSize, RenderSnapshot};
use terminal_pty::{Pty, PtyGridSize, PtyOutput, SpawnSpec, find_executable};

const CELL: (u32, u32) = (8, 16);

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(
        args.next()
            .expect("usage: resize_capture <out_dir> [from] [to] [rows]"),
    );
    let from: u16 = args.next().map_or(Ok(158), |s| s.parse())?;
    // One width, or a comma list to imitate a divider drag (one resize per frame).
    let to: Vec<u16> = args
        .next()
        .unwrap_or_else(|| "39".into())
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let rows: u16 = args.next().map_or(Ok(40), |s| s.parse())?;
    std::fs::create_dir_all(&out)?;

    let shell = find_executable("pwsh.exe")
        .or_else(|| find_executable("powershell.exe"))
        .expect("PowerShell on PATH");
    let spec = SpawnSpec::new(shell).arg("-NoLogo").arg("-NoProfile");

    let mut engine = Engine::new(EngineOptions {
        size: GridSize { cols: from, rows },
        scrollback_lines: 1000,
        cell_px: CELL,
        colors: None,
        cursor_shape: CursorShape::Block,
    })?;
    let pty = Pty::spawn(&spec, pty_size(from, rows))?;

    let startup = pump(&pty, &mut engine, Duration::from_millis(1500));
    save(&out, "0-startup", &startup, &mut engine)?;

    pty.write(b"Get-ChildItem $HOME\r".to_vec())?;
    let listed = pump(&pty, &mut engine, Duration::from_millis(1500));
    save(&out, "1-listed", &listed, &mut engine)?;

    // Same order as the app: engine first, then ConPTY.
    let mut resized = Vec::new();
    for (i, &cols) in to.iter().enumerate() {
        engine.resize(GridSize { cols, rows }, CELL, i as u64 + 1)?;
        pty.resize(pty_size(cols, rows))?;
        if i + 1 < to.len() {
            resized.extend(pump_for(&pty, &mut engine, Duration::from_millis(16)));
        }
    }
    resized.extend(pump(&pty, &mut engine, Duration::from_millis(2000)));
    save(&out, "2-resized", &resized, &mut engine)?;

    pty.shutdown();
    println!("wrote {}", out.display());
    Ok(())
}

fn pty_size(cols: u16, rows: u16) -> PtyGridSize {
    PtyGridSize {
        cols,
        rows,
        pixel_width: (u32::from(cols) * CELL.0) as u16,
        pixel_height: (u32::from(rows) * CELL.1) as u16,
    }
}

/// Feed output to the engine until the PTY has been quiet for `idle`.
fn pump(pty: &Pty, engine: &mut Engine, idle: Duration) -> Vec<u8> {
    let mut raw = Vec::new();
    let hard_stop = Instant::now() + Duration::from_secs(20);
    let mut last = Instant::now();
    while last.elapsed() < idle && Instant::now() < hard_stop {
        match pty.output().recv_timeout(Duration::from_millis(50)) {
            Ok(PtyOutput::Data(d)) => {
                engine.write(&d);
                let replies = engine.take_replies();
                if !replies.is_empty() {
                    let _ = pty.write(replies);
                }
                raw.extend_from_slice(&d);
                last = Instant::now();
            }
            Ok(PtyOutput::Eof) => break,
            Err(_) => {}
        }
    }
    raw
}

/// Feed output to the engine for exactly `span` (one drag frame).
fn pump_for(pty: &Pty, engine: &mut Engine, span: Duration) -> Vec<u8> {
    let mut raw = Vec::new();
    let end = Instant::now() + span;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Ok(PtyOutput::Data(d)) = pty.output().recv_timeout(left) {
            engine.write(&d);
            let replies = engine.take_replies();
            if !replies.is_empty() {
                let _ = pty.write(replies);
            }
            raw.extend_from_slice(&d);
        }
    }
    raw
}

fn save(dir: &Path, phase: &str, raw: &[u8], engine: &mut Engine) -> anyhow::Result<()> {
    std::fs::write(dir.join(format!("{phase}.raw")), raw)?;
    std::fs::write(dir.join(format!("{phase}.esc.txt")), escape(raw))?;
    std::fs::write(
        dir.join(format!("{phase}.screen.txt")),
        screen(&engine.snapshot()?),
    )?;
    Ok(())
}

fn escape(raw: &[u8]) -> String {
    let mut s = String::new();
    for &b in raw {
        match b {
            0x1b => s.push_str("\\e"),
            b'\r' => s.push_str("\\r"),
            b'\n' => s.push_str("\\n\n"),
            0x20..=0x7e => s.push(b as char),
            _ => s.push_str(&format!("\\x{b:02x}")),
        }
    }
    s
}

fn screen(snap: &RenderSnapshot) -> String {
    let cols = usize::from(snap.size.cols);
    let mut s = format!(
        "{}x{}\n+{}+\n",
        snap.size.cols,
        snap.size.rows,
        "-".repeat(cols)
    );
    for line in &snap.lines {
        let text: String = line
            .cells
            .iter()
            .map(|c| {
                if c.text.is_empty() {
                    " ".to_string()
                } else {
                    c.text.clone()
                }
            })
            .collect();
        s.push_str(&format!(
            "|{text}|{}\n",
            if line.wrapped { " (wrapped)" } else { "" }
        ));
        if line.cells.iter().any(|c| c.background.is_some()) {
            let mask: String = line
                .cells
                .iter()
                .map(|c| if c.background.is_some() { '^' } else { ' ' })
                .collect();
            s.push_str(&format!(" {mask}\n"));
        }
    }
    s
}
