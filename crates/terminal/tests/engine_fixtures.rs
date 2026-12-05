//! Deterministic headless VT fixtures: no window, no PTY.

use terminal_core::{
    CellWidth, CursorShape, Engine, EngineOptions, GridSize, KeyCode, KeyInput, Modifiers, Rgb,
    TerminalEvent, UnderlineKind,
};

fn engine(cols: u16, rows: u16) -> Engine {
    Engine::new(EngineOptions {
        size: GridSize { cols, rows },
        scrollback_lines: 100,
        cell_px: (8, 16),
        colors: None,
        cursor_shape: CursorShape::Block,
    })
    .expect("engine")
}

#[test]
fn plain_text_and_cursor_position() {
    let mut e = engine(20, 4);
    e.write(b"hello\r\nworld");
    let s = e.snapshot().unwrap();
    assert_eq!(s.size, GridSize { cols: 20, rows: 4 });
    assert_eq!(s.text_lines()[..2], ["hello", "world"]);
    let c = s.cursor.expect("cursor visible");
    assert_eq!((c.col, c.row), (5, 1));
}

#[test]
fn sgr_truecolor_256_and_styles() {
    let mut e = engine(20, 2);
    e.write(b"\x1b[38;2;255;128;0;1;3;4mA\x1b[0m\x1b[48;5;196;9mB\x1b[0m\x1b[7mC\x1b[0m");
    let s = e.snapshot().unwrap();
    let row = &s.lines[0].cells;

    assert_eq!(row[0].text, "A");
    assert_eq!(row[0].foreground, Rgb::new(255, 128, 0));
    assert!(row[0].style.bold && row[0].style.italic);
    assert_eq!(row[0].style.underline, UnderlineKind::Single);

    // Palette index 196 is pure red in the xterm 256-color cube.
    assert_eq!(row[1].background, Some(Rgb::new(255, 0, 0)));
    assert!(row[1].style.strikethrough);

    // Inverse video swaps default fg/bg.
    assert_eq!(row[2].background, Some(s.default_foreground));
    assert_eq!(row[2].foreground, s.default_background);
}

#[test]
fn cursor_positioning_and_erase() {
    let mut e = engine(10, 3);
    e.write(b"XXXXXXXXXX\x1b[1;4HAB\x1b[3;1Hbottom");
    e.write(b"\x1b[1;7H\x1b[K"); // erase to end of line from col 7
    let s = e.snapshot().unwrap();
    assert_eq!(s.text_lines(), ["XXXABX", "", "bottom"]);
    assert!(
        s.lines[0].cells[6].text.is_empty(),
        "erased cell has no text"
    );
}

#[test]
fn alternate_screen_restores_primary() {
    let mut e = engine(10, 3);
    e.write(b"primary");
    e.write(b"\x1b[?1049h\x1b[2J\x1b[Halt");
    assert!(e.snapshot().unwrap().contains_text("alt"));
    assert!(!e.snapshot().unwrap().contains_text("primary"));
    e.write(b"\x1b[?1049l");
    let s = e.snapshot().unwrap();
    assert!(s.contains_text("primary"));
    assert!(!s.contains_text("alt"));
}

#[test]
fn wide_cjk_and_emoji_cells() {
    let mut e = engine(10, 2);
    e.write("漢a😀".as_bytes());
    let s = e.snapshot().unwrap();
    let row = &s.lines[0].cells;
    assert_eq!(row[0].text, "漢");
    assert_eq!(row[0].width, CellWidth::WideLeading);
    assert_eq!(row[1].width, CellWidth::WideContinuation);
    assert!(row[1].text.is_empty(), "continuation never carries a glyph");
    assert_eq!(row[2].text, "a");
    assert_eq!(row[3].text, "😀");
    assert_eq!(row[3].width, CellWidth::WideLeading);
    assert_eq!(s.lines[0].text(), "漢a😀");
    assert_eq!(s.cursor.unwrap().col, 5);
}

#[test]
fn combining_marks_stay_in_one_cell() {
    let mut e = engine(10, 1);
    e.write("e\u{0301}x".as_bytes());
    let s = e.snapshot().unwrap();
    assert_eq!(s.lines[0].cells[0].text, "e\u{0301}");
    assert_eq!(s.lines[0].cells[1].text, "x");
}

#[test]
fn utf8_split_across_writes() {
    let mut e = engine(10, 1);
    let bytes = "é漢".as_bytes();
    for b in bytes {
        e.write(std::slice::from_ref(b));
    }
    assert_eq!(e.snapshot().unwrap().lines[0].text(), "é漢");
}

#[test]
fn malformed_input_does_not_corrupt_state() {
    let mut e = engine(20, 2);
    e.write(b"\xff\xfe\x1b[999999999;99999999H\x1b]2;\x1b[?zz\x1b[38;2;999;0;0m");
    e.write(b"\x1b[0m\x1b[Hok");
    let s = e.snapshot().unwrap();
    assert!(s.lines[0].text().contains("ok"), "{:?}", s.text_lines());
    assert_eq!(s.size, GridSize { cols: 20, rows: 2 });
}

#[test]
fn device_status_report_generates_reply() {
    let mut e = engine(20, 5);
    e.write(b"\x1b[3;7H\x1b[6n");
    assert_eq!(e.take_replies(), b"\x1b[3;7R");
    assert!(e.take_replies().is_empty(), "replies are drained");
}

#[test]
fn primary_device_attributes_reply() {
    let mut e = engine(20, 5);
    e.write(b"\x1b[c");
    let reply = e.take_replies();
    assert!(
        reply.starts_with(b"\x1b[?62"),
        "DA1 reply: {:?}",
        reply.escape_ascii().to_string()
    );
}

#[test]
fn decrqm_mode_query_reply() {
    let mut e = engine(20, 5);
    e.write(b"\x1b[?7$p"); // wraparound is set by default
    assert_eq!(e.take_replies(), b"\x1b[?7;1$y");
}

#[test]
fn title_is_sanitized_and_reported() {
    let mut e = engine(20, 2);
    e.write(b"\x1b]2;my\x07ti\x01tle\x1b\\");
    e.write(b"\x1b]2;clean title\x1b\\");
    let events = e.drain_events();
    assert!(events.contains(&TerminalEvent::TitleChanged("clean title".into())));
    for ev in events {
        if let TerminalEvent::TitleChanged(t) = ev {
            assert!(!t.chars().any(char::is_control));
        }
    }
}

#[test]
fn osc7_directory_is_reported() {
    // The form the PowerShell integration emits at each prompt.
    let mut e = engine(20, 2);
    e.write(b"\x1b]7;file://localhost/C:/Users/me/My%20Dir\x07");
    let events = e.drain_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            TerminalEvent::DirectoryChanged(d) if d.ends_with("/C:/Users/me/My%20Dir")
        )),
        "{events:?}"
    );
}

#[test]
fn bell_event() {
    let mut e = engine(10, 1);
    e.write(b"\x07");
    assert_eq!(e.drain_events(), vec![TerminalEvent::Bell]);
}

#[test]
fn resize_reflows_and_updates_epoch() {
    let mut e = engine(10, 3);
    e.write(b"0123456789abcdef");
    e.resize(GridSize { cols: 20, rows: 4 }, (8, 16), 7)
        .unwrap();
    let s = e.snapshot().unwrap();
    assert_eq!(s.size, GridSize { cols: 20, rows: 4 });
    assert_eq!(s.layout_epoch, 7);
    assert!(s.contains_text("0123456789abcdef"), "{:?}", s.text_lines());

    // Degenerate sizes are clamped, never zero.
    e.resize(GridSize { cols: 0, rows: 0 }, (8, 16), 8).unwrap();
    let s = e.snapshot().unwrap();
    assert!(s.size.cols >= 1 && s.size.rows >= 1);
}

#[test]
fn scrollback_and_viewport_scroll() {
    let mut e = engine(10, 3);
    for i in 0..10 {
        e.write(format!("line{i}\r\n").as_bytes());
    }
    let s = e.snapshot().unwrap();
    assert!(s.viewport.at_bottom);
    assert!(s.viewport.scrollback_rows > 0);
    assert!(s.contains_text("line9"));

    e.scroll(-5).unwrap();
    let s = e.snapshot().unwrap();
    assert!(!s.viewport.at_bottom);
    assert!(!s.contains_text("line9"));

    e.scroll_to_bottom().unwrap();
    assert!(e.snapshot().unwrap().contains_text("line9"));
}

#[test]
fn generation_increases() {
    let mut e = engine(10, 1);
    let a = e.snapshot().unwrap().generation;
    let b = e.snapshot().unwrap().generation;
    assert!(b > a);
}

#[test]
fn cursor_style_and_visibility() {
    let mut e = engine(10, 2);
    e.write(b"\x1b[6 q");
    assert_eq!(
        e.snapshot().unwrap().cursor.unwrap().shape,
        CursorShape::Bar
    );
    e.write(b"\x1b[?25l");
    assert!(e.snapshot().unwrap().cursor.is_none());
}

#[test]
fn default_cursor_shape() {
    let shape = |e: &mut Engine| e.snapshot().unwrap().cursor.unwrap().shape;
    let mut e = Engine::new(EngineOptions {
        cursor_shape: CursorShape::Bar,
        ..EngineOptions::default()
    })
    .unwrap();
    assert_eq!(shape(&mut e), CursorShape::Bar);
    // A program's choice wins until it resets to the default.
    e.write(b"\x1b[2 q");
    assert_eq!(shape(&mut e), CursorShape::Block);
    e.write(b"\x1b[0 q");
    assert_eq!(shape(&mut e), CursorShape::Bar);
    // Changing the default applies at once.
    e.set_default_cursor_shape(CursorShape::Block).unwrap();
    assert_eq!(shape(&mut e), CursorShape::Block);
    e.set_default_cursor_shape(CursorShape::Bar).unwrap();
    assert_eq!(shape(&mut e), CursorShape::Bar);
}

fn key(code: KeyCode) -> KeyInput {
    KeyInput::new(code, Modifiers::default())
}

#[test]
fn key_encoding_respects_modes() {
    let mut e = engine(10, 2);
    assert_eq!(e.encode_key(&key(KeyCode::Up)).unwrap(), b"\x1b[A");
    assert_eq!(e.encode_key(&key(KeyCode::Enter)).unwrap(), b"\r");
    assert_eq!(e.encode_key(&key(KeyCode::Backspace)).unwrap(), b"\x7f");

    let ctrl_c = KeyInput::new(
        KeyCode::Char('c'),
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    assert_eq!(e.encode_key(&ctrl_c).unwrap(), b"\x03");

    let mut alt_x = KeyInput::new(
        KeyCode::Char('x'),
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    alt_x.text = Some("x".into());
    assert_eq!(e.encode_key(&alt_x).unwrap(), b"\x1bx");

    // Application cursor keys (DECCKM) change arrow encoding.
    e.write(b"\x1b[?1h");
    assert_eq!(e.encode_key(&key(KeyCode::Up)).unwrap(), b"\x1bOA");
}

#[test]
fn paste_encoding_brackets_and_sanitizes() {
    let mut e = engine(10, 2);
    assert_eq!(e.encode_paste("a\nb").unwrap(), b"a\rb");
    e.write(b"\x1b[?2004h");
    let p = e.encode_paste("x\x1by").unwrap();
    assert!(p.starts_with(b"\x1b[200~") && p.ends_with(b"\x1b[201~"));
    let inner = &p[6..p.len() - 6];
    assert!(!inner.contains(&0x1b), "ESC inside paste is neutralized");
}

#[test]
fn color_scheme_applies_live() {
    use terminal_core::ColorScheme;
    let mut e = engine(10, 2);
    e.write(b"\x1b[31mR\x1b[0mD");
    let before = e.snapshot().unwrap();
    let ghostty = ColorScheme::ghostty_default();
    assert_eq!(before.default_foreground, ghostty.foreground);
    assert_eq!(before.default_background, ghostty.background);
    assert_eq!(before.lines[0].cells[0].foreground, ghostty.ansi[1]);
    assert_eq!(before.ansi, ghostty.ansi, "snapshot carries the palette");

    let mut ansi = [Rgb::new(0, 0, 0); 16];
    ansi[1] = Rgb::new(0xf7, 0x76, 0x8e);
    let scheme = ColorScheme {
        foreground: Rgb::new(0xc0, 0xca, 0xf5),
        background: Rgb::new(0x1a, 0x1b, 0x26),
        cursor: Rgb::new(0x7a, 0xa2, 0xf7),
        ansi,
    };
    e.set_colors(Some(&scheme)).unwrap();
    let s = e.snapshot().unwrap();
    assert_eq!(s.default_background, scheme.background);
    assert_eq!(s.default_foreground, scheme.foreground);
    assert_eq!(
        s.lines[0].cells[0].foreground, ansi[1],
        "palette text re-colored"
    );
    assert_eq!(s.lines[0].cells[1].foreground, scheme.foreground);
    assert_eq!(s.cursor.and_then(|c| c.color), Some(scheme.cursor));
    assert_eq!(s.ansi, scheme.ansi, "snapshot carries the scheme palette");

    // `None` restores Ghostty's own colors.
    e.set_colors(None).unwrap();
    let s = e.snapshot().unwrap();
    assert_eq!(s.default_background, before.default_background);
    assert_eq!(
        s.lines[0].cells[0].foreground,
        before.lines[0].cells[0].foreground
    );

    // A program's OSC 11 override wins over the scheme.
    e.set_colors(Some(&scheme)).unwrap();
    e.write(b"\x1b]11;rgb:12/34/56\x1b\\");
    assert_eq!(
        e.snapshot().unwrap().default_background,
        Rgb::new(0x12, 0x34, 0x56)
    );
}
