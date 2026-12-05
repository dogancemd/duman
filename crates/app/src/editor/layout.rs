//! Wraps editor text into grid rows. The first row starts at the prompt's
//! end column; later rows (soft-wrapped or after a newline) start at 0.
//! Widths follow the terminal's cell model (wide characters take two cells
//! and never split across rows).

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Cells a tab occupies in the editor (drawn as spaces).
pub const TAB_WIDTH: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// Byte range of the grapheme in the text.
    pub range: Range<usize>,
    pub col: usize,
    pub width: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisualLine {
    /// Byte range in the text, without the line break.
    pub range: Range<usize>,
    pub glyphs: Vec<Glyph>,
    pub start_col: usize,
    /// Ends at a newline in the text (rather than wrapping or ending).
    pub hard_break: bool,
}

impl VisualLine {
    fn new(start: usize, start_col: usize) -> Self {
        Self {
            range: start..start,
            glyphs: Vec::new(),
            start_col,
            hard_break: false,
        }
    }

    pub fn end_col(&self) -> usize {
        self.glyphs
            .last()
            .map_or(self.start_col, |g| g.col + g.width)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLayout {
    pub lines: Vec<VisualLine>,
    pub cols: usize,
}

pub fn grapheme_width(g: &str) -> usize {
    if g == "\t" {
        TAB_WIDTH
    } else {
        g.width().clamp(1, 2)
    }
}

pub fn is_line_break(g: &str) -> bool {
    g == "\n" || g == "\r\n" || g == "\r"
}

pub fn layout(text: &str, first_col: usize, cols: usize) -> TextLayout {
    let cols = cols.max(2);
    let mut lines = Vec::new();
    let mut line = VisualLine::new(0, first_col.min(cols - 1));
    let mut col = line.start_col;
    for (i, g) in text.grapheme_indices(true) {
        if is_line_break(g) {
            line.range.end = i;
            line.hard_break = true;
            lines.push(std::mem::replace(
                &mut line,
                VisualLine::new(i + g.len(), 0),
            ));
            col = 0;
            continue;
        }
        let width = grapheme_width(g).min(cols);
        if col + width > cols && col > 0 {
            line.range.end = i;
            lines.push(std::mem::replace(&mut line, VisualLine::new(i, 0)));
            col = 0;
        }
        line.glyphs.push(Glyph {
            range: i..i + g.len(),
            col,
            width,
        });
        col += width;
    }
    line.range.end = text.len();
    let full = col >= cols;
    lines.push(line);
    if full {
        // A caret after the last cell needs a row of its own.
        lines.push(VisualLine::new(text.len(), 0));
    }
    TextLayout { lines, cols }
}

impl TextLayout {
    /// Row and column of the caret at byte `offset`. An offset at a soft
    /// wrap belongs to the start of the following row.
    pub fn position(&self, offset: usize) -> (usize, usize) {
        for (row, line) in self.lines.iter().enumerate() {
            let last = row + 1 == self.lines.len();
            let inside =
                offset < line.range.end || (offset == line.range.end && (last || line.hard_break));
            if offset >= line.range.start && inside {
                let col = line
                    .glyphs
                    .iter()
                    .find(|g| g.range.start >= offset)
                    .map_or_else(|| line.end_col(), |g| g.col);
                return (row, col);
            }
        }
        let last = self.lines.len() - 1;
        (last, self.lines[last].end_col())
    }

    /// Nearest caret offset to cell position `x` (fractional columns) on
    /// `row`; rows outside the text clamp to the first or last row.
    pub fn offset_at(&self, row: usize, x: f32) -> usize {
        let line = &self.lines[row.min(self.lines.len() - 1)];
        for g in &line.glyphs {
            if x < g.col as f32 + g.width as f32 / 2. {
                return g.range.start;
            }
        }
        line.range.end
    }

    /// Caret offset one row up or down from `offset`, keeping `col` (the
    /// remembered column). `None` when there is no such row.
    pub fn vertical(&self, offset: usize, down: bool, col: usize) -> Option<usize> {
        let (row, _) = self.position(offset);
        let target = if down { row + 1 } else { row.checked_sub(1)? };
        if target >= self.lines.len() {
            return None;
        }
        Some(self.offset_at(target, col as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_from_prompt_column() {
        let l = layout("abcdef", 7, 10);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[0].range, 0..3);
        assert_eq!(l.lines[0].start_col, 7);
        assert_eq!(l.lines[1].range, 3..6);
        assert_eq!(l.position(0), (0, 7));
        assert_eq!(l.position(3), (1, 0));
        assert_eq!(l.position(6), (1, 3));
    }

    #[test]
    fn hard_breaks_start_at_column_zero() {
        let l = layout("ab\ncd", 5, 80);
        assert_eq!(l.lines.len(), 2);
        assert!(l.lines[0].hard_break);
        assert_eq!(l.lines[1].range, 3..5);
        assert_eq!(l.position(2), (0, 7));
        assert_eq!(l.position(3), (1, 0));
        // Empty last line after a trailing newline.
        let l = layout("ab\n", 0, 80);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.position(3), (1, 0));
    }

    #[test]
    fn wide_characters_do_not_split() {
        let l = layout("a漢字", 0, 4);
        assert_eq!(l.lines[0].glyphs.len(), 2);
        assert_eq!(l.lines[1].glyphs[0].col, 0);
        assert_eq!(l.position("a漢".len()), (1, 0));
    }

    #[test]
    fn caret_after_full_row_gets_a_new_row() {
        let l = layout("abcd", 0, 4);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.position(4), (1, 0));
        assert_eq!(l.position(3), (0, 3));
    }

    #[test]
    fn hit_testing_uses_cell_midpoints() {
        let l = layout("ab漢c", 2, 80);
        assert_eq!(l.offset_at(0, 0.), 0);
        assert_eq!(l.offset_at(0, 2.4), 0);
        assert_eq!(l.offset_at(0, 2.6), 1);
        // The wide glyph spans columns 4-5; its midpoint is 5.
        assert_eq!(l.offset_at(0, 4.9), 2);
        assert_eq!(l.offset_at(0, 5.1), 2 + "漢".len());
        assert_eq!(l.offset_at(0, 50.), l.lines[0].range.end);
        assert_eq!(l.offset_at(9, 0.), 0);
    }

    #[test]
    fn vertical_moves_keep_the_column() {
        let text = "one\nlonger line\nx";
        let l = layout(text, 0, 80);
        let start_of_e = 2;
        let down = l.vertical(start_of_e, true, 2).unwrap();
        assert_eq!(down, 4 + 2);
        let down2 = l.vertical(down, true, 2).unwrap();
        assert_eq!(down2, text.len());
        assert_eq!(l.vertical(down2, true, 2), None);
        assert_eq!(l.vertical(0, false, 0), None);
    }

    #[test]
    fn combining_marks_and_tabs() {
        let l = layout("e\u{301}\tx", 0, 80);
        let g = &l.lines[0].glyphs;
        assert_eq!(g.len(), 3);
        assert_eq!((g[0].width, g[1].width, g[2].col), (1, TAB_WIDTH, 5));
    }
}
