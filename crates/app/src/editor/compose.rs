//! Draws the editor into a copy of the terminal grid so the regular cell
//! painter renders it: the text starts at the shell's cursor (the end of
//! its prompt), selection and IME composition become cell styles, and the
//! completion list is drawn as a box of cells. When the text needs more
//! rows than remain below the prompt, the whole view shifts up.

use terminal_core::{
    Cell, CellStyle, CellWidth, Cursor, RenderLine, RenderSnapshot, Rgb, UnderlineKind,
};
use unicode_segmentation::UnicodeSegmentation;

use super::layout::{self, grapheme_width};
use super::{Editor, highlight};

pub const SELECTION_BG: Rgb = Rgb::new(0x26, 0x4f, 0x78);
pub const POPUP_BG: Rgb = Rgb::new(0x30, 0x30, 0x34);
pub const POPUP_SELECTED_BG: Rgb = Rgb::new(0x04, 0x51, 0x8c);
/// Most completion rows shown at once.
pub const POPUP_ROWS: usize = 8;

/// Where the editor ended up on the grid, for mouse hit testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorFrame {
    /// Grid row of the editor's first row (negative when shifted off top).
    pub top_row: isize,
    /// Editor rows (wrapped lines).
    pub rows: usize,
    pub first_col: usize,
    pub cols: usize,
}

impl EditorFrame {
    /// Editor row for grid `row`: `None` above the editor; rows below it
    /// clamp to the last editor row.
    pub fn editor_row(&self, row: usize) -> Option<usize> {
        let r = row as isize - self.top_row;
        (r >= 0).then(|| (r as usize).min(self.rows.saturating_sub(1)))
    }
}

pub struct Composed {
    pub lines: Vec<RenderLine>,
    pub cursor: Option<Cursor>,
    pub frame: EditorFrame,
}

fn cell(text: &str, fg: Rgb, bg: Option<Rgb>, width: CellWidth) -> Cell {
    Cell {
        text: text.to_owned(),
        foreground: fg,
        background: bg,
        style: CellStyle::default(),
        width,
    }
}

/// Blank the halves of wide characters cut by a box edge at `col`.
fn split_wide_at(cells: &mut [Cell], col: usize) {
    if cells
        .get(col)
        .is_some_and(|c| c.width == CellWidth::WideContinuation)
        && col > 0
    {
        cells[col - 1] = Cell::default();
        cells[col] = Cell::default();
    }
}

/// Render `snap` with the editor drawn at `anchor` (the shell's cursor at
/// its prompt). `None` without an anchor (e.g. scrolled back).
pub fn compose(
    snap: &RenderSnapshot,
    anchor: Option<Cursor>,
    editor: &Editor,
    marked: Option<&str>,
) -> Option<Composed> {
    let anchor = anchor?;
    let rows = snap.lines.len();
    let cols = usize::from(snap.size.cols).max(2);
    let anchor_row = usize::from(anchor.row);
    let anchor_col = usize::from(anchor.col).min(cols - 1);
    if anchor_row >= rows {
        return None;
    }

    // IME composition is shown inline at the caret.
    let source = editor.text();
    let (text, caret, marked_range) = match marked.filter(|m| !m.is_empty()) {
        Some(m) => {
            let c = editor.cursor();
            (
                format!("{}{m}{}", &source[..c], &source[c..]),
                c + m.len(),
                Some(c..c + m.len()),
            )
        }
        None => (source.to_owned(), editor.cursor(), None),
    };
    let selection = if marked_range.is_none() {
        editor.selection()
    } else {
        None
    };
    let lay = layout::layout(&text, anchor_col, cols);
    let fg = snap.default_foreground;
    let mut tokens = highlight::highlight(&text);
    super::commands::mark_unknown(
        &text,
        &mut tokens,
        &editor.commands,
        editor.typing.then_some(caret),
    );
    let token_at = |at: usize| tokens.get(at).copied().unwrap_or(highlight::Token::Default);
    let token_fg =
        |at: usize| highlight::color(token_at(at), fg, snap.default_background, &snap.ansi);
    let error_underline = highlight::error_underline(snap.default_background, &snap.ansi);

    let mut lines: Vec<RenderLine> = snap.lines[..anchor_row].to_vec();
    for (i, vl) in lay.lines.iter().enumerate() {
        let mut cells = if i == 0 {
            let mut c = snap.lines[anchor_row].cells.clone();
            c.truncate(anchor_col);
            c
        } else {
            Vec::new()
        };
        cells.resize(cols, Cell::default());
        split_wide_at(&mut cells, anchor_col);
        for g in &vl.glyphs {
            let selected = selection
                .as_ref()
                .is_some_and(|s| s.start <= g.range.start && g.range.end <= s.end);
            let bg = selected.then_some(SELECTION_BG);
            let s = &text[g.range.clone()];
            let shown = if s == "\t" || s.chars().all(char::is_control) {
                if s == "\t" { " " } else { "?" }
            } else {
                s
            };
            let width = if g.width == 2 {
                CellWidth::WideLeading
            } else {
                CellWidth::Single
            };
            let glyph_fg = token_fg(g.range.start);
            let mut c = cell(shown, glyph_fg, bg, width);
            if marked_range
                .as_ref()
                .is_some_and(|m| m.start <= g.range.start && g.range.end <= m.end)
            {
                c.style.underline = UnderlineKind::Single;
            } else if token_at(g.range.start) == highlight::Token::UnknownCommand {
                c.style.underline = UnderlineKind::Dashed;
                c.style.underline_color = Some(error_underline);
            }
            cells[g.col] = c;
            for extra in 1..g.width {
                let w = if g.width == 2 {
                    CellWidth::WideContinuation
                } else {
                    CellWidth::Single
                };
                cells[g.col + extra] = cell("", glyph_fg, bg, w);
            }
        }
        // A selected line break shows as one highlighted cell.
        if vl.hard_break
            && let Some(s) = &selection
            && s.start <= vl.range.end
            && vl.range.end < s.end
        {
            let at = vl.end_col().min(cols - 1);
            cells[at].background = Some(SELECTION_BG);
        }
        lines.push(RenderLine {
            cells,
            wrapped: !vl.hard_break && i + 1 < lay.lines.len(),
        });
    }
    let editor_end = anchor_row + lay.lines.len();
    lines.extend(snap.lines.iter().skip(editor_end).cloned());

    // Visible window: the bottom of everything, but never past the caret.
    let (caret_row, caret_col) = lay.position(caret);
    let caret_v = anchor_row + caret_row;
    let mut start = lines.len().saturating_sub(rows);
    if caret_v < start {
        start = caret_v;
    }

    if marked_range.is_none()
        && let Some(popup) = editor.popup()
    {
        let word_col = lay.position(popup.start).1;
        draw_popup(
            &mut lines,
            &popup,
            word_col,
            caret_v,
            start..start + rows,
            cols,
            fg,
        );
    }

    let lines: Vec<RenderLine> = lines.into_iter().skip(start).take(rows).collect();
    Some(Composed {
        lines,
        cursor: Some(Cursor {
            col: caret_col.min(cols - 1) as u16,
            row: (caret_v - start) as u16,
            at_wide_tail: false,
            ..anchor
        }),
        frame: EditorFrame {
            top_row: anchor_row as isize - start as isize,
            rows: lay.lines.len(),
            first_col: anchor_col,
            cols,
        },
    })
}

fn draw_popup(
    lines: &mut [RenderLine],
    popup: &super::Popup<'_>,
    word_col: usize,
    caret_row: usize,
    window: std::ops::Range<usize>,
    cols: usize,
    fg: Rgb,
) {
    let below = window.end.saturating_sub(caret_row + 1);
    let above = caret_row.saturating_sub(window.start);
    let wanted = popup.items.len().min(POPUP_ROWS);
    let (top, count) = if below >= wanted || below >= above {
        (caret_row + 1, wanted.min(below))
    } else {
        (caret_row - wanted.min(above), wanted.min(above))
    };
    if count == 0 {
        return;
    }
    let first = (popup.selected + 1).saturating_sub(count);
    let label_width = popup.items[first..first + count]
        .iter()
        .map(|i| text_width(&i.label))
        .max()
        .unwrap_or(0);
    let width = (label_width + 2).min(cols);
    let left = word_col.min(cols - width);

    for (k, item) in popup.items[first..first + count].iter().enumerate() {
        let Some(line) = lines.get_mut(top + k) else {
            continue;
        };
        line.cells.resize(cols, Cell::default());
        line.wrapped = false;
        let cells = &mut line.cells;
        split_wide_at(cells, left);
        split_wide_at(cells, left + width);
        let bg = if first + k == popup.selected {
            POPUP_SELECTED_BG
        } else {
            POPUP_BG
        };
        for c in &mut cells[left..left + width] {
            *c = cell("", fg, Some(bg), CellWidth::Single);
        }
        let mut col = left + 1;
        for g in item.label.graphemes(true) {
            let w = grapheme_width(g);
            if col + w > left + width - 1 {
                break;
            }
            let shown = if g.chars().all(char::is_control) {
                " "
            } else {
                g
            };
            if w == 2 {
                cells[col] = cell(shown, fg, Some(bg), CellWidth::WideLeading);
                cells[col + 1] = cell("", fg, Some(bg), CellWidth::WideContinuation);
            } else {
                cells[col] = cell(shown, fg, Some(bg), CellWidth::Single);
            }
            col += w;
        }
    }
}

fn text_width(s: &str) -> usize {
    s.graphemes(true).map(grapheme_width).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use terminal_core::{
        CompletionItem, Completions, CursorShape, GridSize, InputModes, KeyCode, Modifiers,
        ViewportState,
    };

    fn snapshot(cols: u16, rows: u16, text: &[&str], cursor: (u16, u16)) -> RenderSnapshot {
        let lines = (0..rows as usize)
            .map(|r| {
                let mut cells: Vec<Cell> = text
                    .get(r)
                    .unwrap_or(&"")
                    .chars()
                    .map(|c| {
                        cell(
                            &c.to_string(),
                            Rgb::new(200, 200, 200),
                            None,
                            CellWidth::Single,
                        )
                    })
                    .collect();
                cells.resize(cols as usize, Cell::default());
                RenderLine {
                    cells,
                    wrapped: false,
                }
            })
            .collect();
        RenderSnapshot {
            size: GridSize { cols, rows },
            lines,
            cursor: Some(Cursor {
                col: cursor.0,
                row: cursor.1,
                shape: CursorShape::Block,
                blinking: false,
                color: None,
                at_wide_tail: false,
            }),
            default_foreground: Rgb::new(255, 255, 255),
            default_background: Rgb::new(0, 0, 0),
            ansi: terminal_core::ColorScheme::ghostty_default().ansi,
            generation: 1,
            layout_epoch: 0,
            viewport: ViewportState::default(),
            modes: InputModes::default(),
        }
    }

    fn texts(c: &Composed) -> Vec<String> {
        c.lines.iter().map(RenderLine::text).collect()
    }

    #[test]
    fn draws_at_the_prompt() {
        let snap = snapshot(20, 3, &["out", "PS> "], (4, 1));
        let mut e = Editor::new();
        e.insert("ls -la");
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        assert_eq!(texts(&c), ["out", "PS> ls -la", ""]);
        let cur = c.cursor.unwrap();
        assert_eq!((cur.col, cur.row), (10, 1));
        assert_eq!(c.frame.top_row, 1);
        assert_eq!(c.frame.editor_row(0), None);
        assert_eq!(c.frame.editor_row(2), Some(0), "below clamps to last row");
    }

    #[test]
    fn overflow_shifts_the_view_up() {
        let snap = snapshot(10, 3, &["a", "b", "PS> "], (4, 2));
        let mut e = Editor::new();
        e.insert("0123456789xy");
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        // 6 cells fit on the prompt row, 4+... the rest wraps below.
        assert_eq!(texts(&c), ["b", "PS> 012345", "6789xy"]);
        assert!(c.lines[1].wrapped);
        let cur = c.cursor.unwrap();
        assert_eq!((cur.col, cur.row), (6, 2));
        assert_eq!(c.frame.top_row, 1);
        assert_eq!(c.frame.rows, 2);
    }

    #[test]
    fn caret_stays_visible_in_tall_text() {
        let snap = snapshot(10, 2, &["PS> "], (4, 0));
        let mut e = Editor::new();
        e.insert("1\n2\n3\n4");
        e.key(
            KeyCode::Home,
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        );
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        assert_eq!(texts(&c), ["PS> 1", "2"]);
        assert_eq!(c.cursor.unwrap().row, 0);
    }

    #[test]
    fn selection_and_wide_cells() {
        let snap = snapshot(20, 2, &["> "], (2, 0));
        let mut e = Editor::new();
        e.insert("a漢b");
        e.key(
            KeyCode::Left,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        e.key(
            KeyCode::Left,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        let cells = &c.lines[0].cells;
        assert_eq!(cells[2].background, None);
        assert_eq!(cells[3].width, CellWidth::WideLeading);
        assert_eq!(cells[3].background, Some(SELECTION_BG));
        assert_eq!(cells[4].width, CellWidth::WideContinuation);
        assert_eq!(cells[5].background, Some(SELECTION_BG));
        assert_eq!(cells[6].background, None);
    }

    #[test]
    fn ime_composition_is_inline_and_underlined() {
        let snap = snapshot(20, 2, &["> "], (2, 0));
        let mut e = Editor::new();
        e.insert("ab");
        e.key(KeyCode::Left, Modifiers::default());
        let c = compose(&snap, snap.cursor, &e, Some("か")).unwrap();
        assert_eq!(texts(&c)[0], "> aかb");
        assert_eq!(c.lines[0].cells[3].style.underline, UnderlineKind::Single);
        assert_eq!(c.cursor.unwrap().col, 5);
    }

    #[test]
    fn completion_popup_below_or_above() {
        let items = vec![
            CompletionItem::new("C:\\Windows", "Windows"),
            CompletionItem::new("C:\\WinSxS", "WinSxS"),
        ];
        let complete = |e: &mut Editor| {
            e.insert("ls C:\\Win");
            e.key(KeyCode::Tab, Modifiers::default());
            e.apply_completions(Completions {
                replacement_index: 3,
                replacement_length: 6,
                items: items.clone(),
            });
        };
        let mut e = Editor::new();
        complete(&mut e);
        let snap = snapshot(30, 4, &["PS> "], (4, 0));
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        assert_eq!(texts(&c)[1], "        Windows");
        assert_eq!(texts(&c)[2], "        WinSxS");
        assert_eq!(c.lines[1].cells[7].background, Some(POPUP_SELECTED_BG));
        assert_eq!(c.lines[2].cells[7].background, Some(POPUP_BG));

        // Prompt on the last row: the list opens above.
        let snap = snapshot(30, 4, &["x", "y", "z", "PS> "], (4, 3));
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        // Drawn over the output rows; the rest of those rows is kept.
        assert_eq!(texts(&c)[1], "y       Windows");
        assert_eq!(texts(&c)[2], "z       WinSxS");
        assert_eq!(texts(&c)[3], "PS> ls C:\\Windows");
    }

    #[test]
    fn no_anchor_means_no_editor() {
        let snap = snapshot(10, 2, &["PS> "], (4, 0));
        assert!(compose(&snap, None, &Editor::new(), None).is_none());
    }

    #[test]
    fn editor_text_is_highlighted() {
        let snap = snapshot(30, 2, &["PS> "], (4, 0));
        let mut e = Editor::new();
        e.insert("ls -r 'x'");
        let c = compose(&snap, snap.cursor, &e, None).unwrap();
        let fg = |col: usize| c.lines[0].cells[col].foreground;
        assert_eq!(fg(0), Rgb::new(200, 200, 200), "prompt keeps its color");
        assert_eq!(fg(4), snap.ansi[11], "command");
        assert_eq!(fg(7), snap.ansi[8], "parameter");
        assert_eq!(fg(10), snap.ansi[6], "string");
    }

    /// Through a real engine snapshot, with Ghostty's palette and a scheme.
    #[test]
    fn highlighting_uses_the_engine_palette() {
        use terminal_core::{ColorScheme, Engine, EngineOptions};
        let mut engine = Engine::new(EngineOptions {
            size: GridSize { cols: 40, rows: 3 },
            ..EngineOptions::default()
        })
        .unwrap();
        engine.write(b"PS> ");
        let mut e = Editor::new();
        e.insert("git status -sb");
        for scheme in [None, crate::palette::ColorPalette::TokyoNight.scheme()] {
            engine.set_colors(scheme.as_ref()).unwrap();
            let snap = engine.snapshot().unwrap();
            let ansi = scheme.unwrap_or_else(ColorScheme::ghostty_default).ansi;
            let c = compose(&snap, snap.cursor, &e, None).unwrap();
            let fg = |col: usize| c.lines[0].cells[col].foreground;
            assert_eq!(texts(&c)[0], "PS> git status -sb");
            assert_eq!(fg(4), ansi[11], "command");
            assert_eq!(fg(8), snap.default_foreground, "argument");
            assert_eq!(fg(15), ansi[8], "parameter");
            assert_ne!(fg(4), snap.default_background, "visible");
        }
    }

    #[test]
    fn unknown_commands_get_a_red_dashed_underline() {
        let snap = snapshot(30, 2, &["PS> "], (4, 0));
        let mut e = Editor::new();
        e.insert("asd x | git");
        let cell = |e: &Editor, col: usize| {
            compose(&snap, snap.cursor, e, None).unwrap().lines[0].cells[col].clone()
        };
        let plain = cell(&e, 4);
        assert_eq!(plain.foreground, snap.ansi[11]);
        assert_eq!(
            plain.style.underline,
            UnderlineKind::None,
            "lists not here yet"
        );

        e.commands = crate::editor::commands::tests::ready_set(&["git"], &[]);
        for col in 4..7 {
            let c = cell(&e, col);
            assert_eq!(c.foreground, snap.ansi[11], "keeps the command color");
            assert_eq!(c.style.underline, UnderlineKind::Dashed);
            assert_eq!(c.style.underline_color, Some(snap.ansi[9]), "bright red");
        }
        assert_eq!(cell(&e, 7).style.underline, UnderlineKind::None, "space");
        assert_eq!(
            cell(&e, 12).style.underline,
            UnderlineKind::None,
            "git is known"
        );

        // The word being typed at the caret waits until typing pauses.
        let mut e2 = Editor::new();
        e2.insert("gti");
        e2.commands = crate::editor::commands::tests::ready_set(&["git"], &[]);
        e2.typing = true;
        assert_eq!(cell(&e2, 4).style.underline, UnderlineKind::None);
        e2.typing = false;
        assert_eq!(cell(&e2, 4).style.underline, UnderlineKind::Dashed);
    }
}
