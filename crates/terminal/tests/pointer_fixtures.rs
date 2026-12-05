//! Headless selection, copy and mouse-report fixtures: no window, no PTY.
//!
//! Geometry used throughout: 10x20 px cells, no padding, so cell (c, r)
//! spans x in [10c, 10c+10) and y in [20r, 20r+20).

use std::time::{Duration, Instant};

use terminal_core::{
    Engine, EngineOptions, GridSize, Modifiers, MouseButton, MouseInput, MouseKind, SurfaceGeometry,
};

fn engine(cols: u16, rows: u16) -> Engine {
    Engine::new(EngineOptions {
        size: GridSize { cols, rows },
        scrollback_lines: 1000,
        cell_px: (10, 20),
        colors: None,
        ..EngineOptions::default()
    })
    .expect("engine")
}

fn geometry(cols: u16, rows: u16) -> SurfaceGeometry {
    SurfaceGeometry {
        width: u32::from(cols) * 10,
        height: u32::from(rows) * 20,
        cell_width: 10,
        cell_height: 20,
        padding_left: 0,
        padding_top: 0,
    }
}

struct Pointer {
    geometry: SurfaceGeometry,
    t0: Instant,
}

impl Pointer {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            geometry: geometry(cols, rows),
            t0: Instant::now(),
        }
    }

    fn at(&self, kind: MouseKind, x: f32, y: f32, mods: Modifiers, ms: u64) -> MouseInput {
        MouseInput {
            kind,
            x,
            y,
            mods,
            geometry: self.geometry,
            time: self.t0 + Duration::from_millis(ms),
        }
    }
}

const NONE: Modifiers = Modifiers {
    shift: false,
    ctrl: false,
    alt: false,
    super_key: false,
};
const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..NONE
};

const LEFT_DOWN: MouseKind = MouseKind::Press(MouseButton::Left);
const LEFT_UP: MouseKind = MouseKind::Release(MouseButton::Left);
const LEFT_DRAG: MouseKind = MouseKind::Move {
    held: Some(MouseButton::Left),
};

#[test]
fn drag_selects_and_copies_text() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"hello world\r\nsecond line");

    e.mouse(&p.at(LEFT_DOWN, 2., 8., NONE, 0)).unwrap();
    let out = e.mouse(&p.at(LEFT_DRAG, 46., 8., NONE, 50)).unwrap();
    assert!(out.redraw && out.pty.is_empty());
    e.mouse(&p.at(LEFT_UP, 46., 8., NONE, 80)).unwrap();

    assert_eq!(e.selection_text().unwrap().as_deref(), Some("hello"));
    let s = e.snapshot().unwrap();
    assert!(s.modes.has_selection);
    // Selected cells are drawn inverted.
    let row = &s.lines[0].cells;
    assert_eq!(row[0].background, Some(row[6].foreground));
    assert_ne!(row[6].background, Some(row[6].foreground));
}

#[test]
/// Ghostty includes a cell once the pointer passes its horizontal midpoint.
fn multi_line_selection_joins_rows_with_newline() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"first\r\nsecond");
    e.mouse(&p.at(LEFT_DOWN, 1., 5., NONE, 0)).unwrap();
    e.mouse(&p.at(LEFT_DRAG, 58., 25., NONE, 40)).unwrap();
    e.mouse(&p.at(LEFT_UP, 58., 25., NONE, 60)).unwrap();
    assert_eq!(
        e.selection_text().unwrap().as_deref(),
        Some("first\nsecond")
    );
}

#[test]
fn soft_wrapped_line_copies_as_one_line() {
    let mut e = engine(10, 4);
    e.write(b"abcdefghijklmno");
    e.select_all().unwrap();
    assert_eq!(
        e.selection_text().unwrap().as_deref(),
        Some("abcdefghijklmno")
    );
}

#[test]
fn double_click_selects_word_triple_click_selects_line() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"hello world");
    // Two quick clicks on "world" (column 7).
    for (i, ms) in [0u64, 100].into_iter().enumerate() {
        e.mouse(&p.at(LEFT_DOWN, 75., 8., NONE, ms)).unwrap();
        e.mouse(&p.at(LEFT_UP, 75., 8., NONE, ms + 20)).unwrap();
        if i == 0 {
            assert_eq!(
                e.selection_text().unwrap(),
                None,
                "single click selects nothing"
            );
        }
    }
    assert_eq!(e.selection_text().unwrap().as_deref(), Some("world"));

    e.mouse(&p.at(LEFT_DOWN, 75., 8., NONE, 200)).unwrap();
    e.mouse(&p.at(LEFT_UP, 75., 8., NONE, 220)).unwrap();
    assert_eq!(e.selection_text().unwrap().as_deref(), Some("hello world"));

    // A slow click starts over and clears the selection.
    e.mouse(&p.at(LEFT_DOWN, 75., 8., NONE, 2000)).unwrap();
    e.mouse(&p.at(LEFT_UP, 75., 8., NONE, 2020)).unwrap();
    assert_eq!(e.selection_text().unwrap(), None);
}

#[test]
fn clear_selection_reports_whether_one_existed() {
    let mut e = engine(20, 2);
    e.write(b"abc");
    assert!(!e.clear_selection().unwrap());
    e.select_all().unwrap();
    assert!(e.clear_selection().unwrap());
    assert!(!e.snapshot().unwrap().modes.has_selection);
}

#[test]
fn sgr_mouse_reports_when_tracking_enabled() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"\x1b[?1000h\x1b[?1006h");
    assert!(e.snapshot().unwrap().modes.mouse_tracking);

    // Cell (2, 1) is reported 1-based as 3;2.
    let down = e.mouse(&p.at(LEFT_DOWN, 25., 30., NONE, 0)).unwrap();
    assert_eq!(down.pty, b"\x1b[<0;3;2M");
    let up = e.mouse(&p.at(LEFT_UP, 25., 30., NONE, 10)).unwrap();
    assert_eq!(up.pty, b"\x1b[<0;3;2m");
    assert_eq!(e.selection_text().unwrap(), None);

    // Normal tracking (1000) does not report plain motion.
    let motion = e
        .mouse(&p.at(MouseKind::Move { held: None }, 55., 30., NONE, 20))
        .unwrap();
    assert!(motion.pty.is_empty());
}

#[test]
fn shift_overrides_mouse_tracking_for_selection() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"hello\x1b[?1000h\x1b[?1006h");
    let down = e.mouse(&p.at(LEFT_DOWN, 2., 8., SHIFT, 0)).unwrap();
    assert!(down.pty.is_empty());
    let drag = e.mouse(&p.at(LEFT_DRAG, 46., 8., SHIFT, 30)).unwrap();
    assert!(drag.pty.is_empty());
    e.mouse(&p.at(LEFT_UP, 46., 8., SHIFT, 40)).unwrap();
    assert_eq!(e.selection_text().unwrap().as_deref(), Some("hello"));
}

#[test]
fn any_event_tracking_reports_motion_and_wheel() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"\x1b[?1003h\x1b[?1006h");
    let motion = e
        .mouse(&p.at(MouseKind::Move { held: None }, 5., 5., NONE, 0))
        .unwrap();
    assert_eq!(motion.pty, b"\x1b[<35;1;1M");
    let wheel = e
        .mouse(&p.at(MouseKind::Wheel(1), 5., 5., NONE, 10))
        .unwrap();
    assert_eq!(wheel.pty, b"\x1b[<64;1;1M");
    let wheel = e
        .mouse(&p.at(MouseKind::Wheel(-2), 5., 5., NONE, 20))
        .unwrap();
    assert_eq!(wheel.pty, b"\x1b[<65;1;1M\x1b[<65;1;1M");
}

#[test]
fn wheel_scrolls_scrollback_without_tracking() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    for i in 0..20 {
        e.write(format!("line {i}\r\n").as_bytes());
    }
    let out = e
        .mouse(&p.at(MouseKind::Wheel(3), 5., 5., NONE, 0))
        .unwrap();
    assert!(out.redraw && out.pty.is_empty());
    assert!(!e.snapshot().unwrap().viewport.at_bottom);
    e.mouse(&p.at(MouseKind::Wheel(-3), 5., 5., NONE, 10))
        .unwrap();
    assert!(e.snapshot().unwrap().viewport.at_bottom);
}

#[test]
fn wheel_sends_arrows_on_alternate_screen() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"\x1b[?1049h\x1b[?1007h");
    let up = e
        .mouse(&p.at(MouseKind::Wheel(2), 5., 5., NONE, 0))
        .unwrap();
    assert_eq!(up.pty, b"\x1b[A\x1b[A");
    // Application cursor keys change the encoding.
    e.write(b"\x1b[?1h");
    let down = e
        .mouse(&p.at(MouseKind::Wheel(-1), 5., 5., NONE, 10))
        .unwrap();
    assert_eq!(down.pty, b"\x1bOB");
}

#[test]
fn focus_reports_only_when_enabled() {
    let mut e = engine(20, 2);
    assert!(e.encode_focus(true).unwrap().is_empty());
    e.write(b"\x1b[?1004h");
    assert_eq!(e.encode_focus(true).unwrap(), b"\x1b[I");
    assert_eq!(e.encode_focus(false).unwrap(), b"\x1b[O");
}

#[test]
fn drag_past_top_edge_autoscrolls_into_history() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    for i in 0..20 {
        e.write(format!("line {i}\r\n").as_bytes());
    }
    e.mouse(&p.at(LEFT_DOWN, 15., 70., NONE, 0)).unwrap();
    e.mouse(&p.at(LEFT_DRAG, 15., -10., NONE, 50)).unwrap();
    assert!(e.autoscroll_active());
    for _ in 0..3 {
        assert!(e.autoscroll_tick().unwrap());
    }
    assert!(!e.snapshot().unwrap().viewport.at_bottom);
    let text = e.selection_text().unwrap().expect("selection");
    assert!(text.lines().count() >= 4, "selection grew: {text:?}");

    e.mouse(&p.at(LEFT_UP, 15., -10., NONE, 200)).unwrap();
    assert!(!e.autoscroll_active());
}

#[test]
fn engine_drops_cleanly_mid_gesture() {
    let mut e = engine(20, 4);
    let p = Pointer::new(20, 4);
    e.write(b"abc");
    e.mouse(&p.at(LEFT_DOWN, 2., 8., NONE, 0)).unwrap();
    e.mouse(&p.at(LEFT_DRAG, 25., 8., NONE, 10)).unwrap();
    drop(e);
}

/// Center of cell (col, row) with the 10x20 test geometry.
fn cell(col: u16, row: u16) -> (f32, f32) {
    (f32::from(col) * 10. + 5., f32::from(row) * 20. + 10.)
}

fn click(e: &mut Engine, p: &Pointer, (x, y): (f32, f32), mods: Modifiers, ms: u64) -> Vec<u8> {
    e.mouse(&p.at(LEFT_DOWN, x, y, mods, ms)).unwrap();
    e.mouse(&p.at(LEFT_UP, x, y, mods, ms + 10)).unwrap().pty
}

fn arrows(seq: &str, n: usize) -> Vec<u8> {
    seq.repeat(n).into_bytes()
}

#[test]
fn click_moves_cursor_left_within_the_input_line() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    e.write(b"PS> hello world"); // cursor at column 15
    assert_eq!(click(&mut e, &p, cell(4, 0), NONE, 0), arrows("\x1b[D", 11));
    // Clicking the cursor cell itself sends nothing.
    assert!(click(&mut e, &p, cell(15, 0), NONE, 1000).is_empty());
}

#[test]
fn click_right_stops_at_end_of_text() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    e.write(b"PS> hello world\x1b[10G"); // text ends at column 14, cursor at 9
    assert_eq!(click(&mut e, &p, cell(12, 0), NONE, 0), arrows("\x1b[C", 3));
    assert_eq!(
        click(&mut e, &p, cell(35, 0), NONE, 1000),
        arrows("\x1b[C", 6)
    );
}

#[test]
fn click_never_moves_into_dim_suggestion_text() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    // PSReadLine-style inline prediction drawn dim after the cursor.
    e.write(b"PS> ls\x1b[2m -la\x1b[0m\x1b[7G");
    assert!(click(&mut e, &p, cell(9, 0), NONE, 0).is_empty());
}

#[test]
fn click_follows_soft_wrapped_input() {
    let mut e = engine(10, 4);
    let p = Pointer::new(10, 4);
    e.write(b"PS> abcdefghijk"); // wraps; cursor at row 1, column 5
    assert_eq!(click(&mut e, &p, cell(4, 0), NONE, 0), arrows("\x1b[D", 11));
}

#[test]
fn click_counts_wide_characters_once() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    e.write("PS> 漢字x".as_bytes()); // 漢 4-5, 字 6-7, x 8, cursor 9
    // The right half of 漢 means 漢.
    assert_eq!(click(&mut e, &p, cell(5, 0), NONE, 0), arrows("\x1b[D", 3));
}

#[test]
fn click_does_not_move_cursor_in_other_cases() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    e.write(b"output line\r\nPS> hello");
    // A different (unwrapped) line.
    assert!(click(&mut e, &p, cell(2, 0), NONE, 0).is_empty());
    // Modifier held.
    assert!(click(&mut e, &p, cell(5, 1), SHIFT, 1000).is_empty());
    // Second click of a double click selects a word instead.
    click(&mut e, &p, cell(5, 1), NONE, 2000);
    assert!(click(&mut e, &p, cell(5, 1), NONE, 2100).is_empty());
    assert_eq!(e.selection_text().unwrap().as_deref(), Some("hello"));
    // A drag selects instead.
    e.mouse(&p.at(LEFT_DOWN, 45., 30., NONE, 5000)).unwrap();
    e.mouse(&p.at(LEFT_DRAG, 75., 30., NONE, 5050)).unwrap();
    assert!(
        e.mouse(&p.at(LEFT_UP, 75., 30., NONE, 5060))
            .unwrap()
            .pty
            .is_empty()
    );
    // Alternate screen (full-screen programs).
    e.write(b"\x1b[?1049h\x1b[2;10H");
    assert!(click(&mut e, &p, cell(2, 1), NONE, 9000).is_empty());
}

#[test]
fn click_uses_application_cursor_keys() {
    let mut e = engine(40, 4);
    let p = Pointer::new(40, 4);
    e.write(b"\x1b[?1hPS> abc");
    assert_eq!(click(&mut e, &p, cell(5, 0), NONE, 0), arrows("\x1bOD", 2));
}

#[test]
fn scrollbar_state_and_absolute_scrolling() {
    let mut e = engine(20, 5);
    for i in 0..30 {
        e.write(format!("line {i}\r\n").as_bytes());
    }
    let snap = e.snapshot().unwrap();
    let sb = snap.viewport.scrollbar;
    assert!(sb.scrollable());
    assert_eq!(sb.len, 5);
    assert_eq!(sb.offset, sb.total - sb.len, "pinned to the bottom");

    e.scroll_to_row(3).unwrap();
    let snap = e.snapshot().unwrap();
    assert_eq!(snap.viewport.scrollbar.offset, 3);
    assert!(!snap.viewport.at_bottom);
    assert_eq!(snap.text_lines()[0], "line 3");

    // Past the end clamps to the active area.
    e.scroll_to_row(10_000).unwrap();
    let snap = e.snapshot().unwrap();
    assert!(snap.viewport.at_bottom);

    let fresh = engine(20, 5).snapshot().unwrap();
    assert!(!fresh.viewport.scrollbar.scrollable());
}
