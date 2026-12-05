//! Input editor for integrated shells (Warp-style): while the shell waits at
//! its prompt, the command line is edited here with ordinary text-editor
//! keys and mouse selection, and only the finished command is sent.
//!
//! This module is UI-free: it maps keys to edits and reports what the view
//! must do (submit, request completions, copy, paste).

pub mod commands;
pub mod compose;
pub mod highlight;
pub mod history;
pub mod layout;

use std::ops::Range;

use terminal_core::{CompletionItem, Completions, KeyCode, Modifiers};
use unicode_segmentation::GraphemeCursor;

pub use history::History;
pub use layout::TextLayout;

const UNDO_LIMIT: usize = 500;

/// What the view should do after a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Handled here; redraw.
    Handled,
    /// Not an editor key: let it propagate (plain characters arrive through
    /// the text input path instead).
    Ignored,
    Submit(String),
    Complete {
        text: String,
        cursor_utf16: usize,
    },
    Copy(String),
    Paste,
    /// Send the key to the shell (e.g. Ctrl+L clears the screen).
    PassThrough,
    /// Scroll the terminal by pages (negative = up).
    ScrollPage(isize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    text: String,
    cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Typing,
    Other,
}

#[derive(Debug)]
struct Completion {
    /// Byte offset where the replaced range starts.
    start: usize,
    /// End of the item currently inserted.
    end: usize,
    items: Vec<CompletionItem>,
    selected: usize,
    /// Restored by Escape.
    before: State,
}

/// The completion list as drawn.
#[derive(Clone, Copy, Debug)]
pub struct Popup<'a> {
    pub items: &'a [CompletionItem],
    pub selected: usize,
    /// Byte offset of the completed word (the list aligns with it).
    pub start: usize,
}

#[derive(Debug)]
pub struct Editor {
    text: String,
    /// Byte offset, always on a grapheme boundary.
    cursor: usize,
    /// Other end of the selection.
    anchor: Option<usize>,
    /// Column kept across vertical moves.
    goal_col: Option<usize>,
    undo: Vec<State>,
    redo: Vec<State>,
    last_edit: Option<EditKind>,
    pub history: History,
    completion: Option<Completion>,
    /// Text and caret the outstanding completion request was made for.
    requested: Option<State>,
    first_col: usize,
    cols: usize,
    revision: u64,
    /// Command names the shell can run (unknown ones are underlined).
    pub commands: commands::CommandSet,
    /// The user is typing: the command name at the caret may be unfinished
    /// and is not marked unknown yet.
    pub typing: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: None,
            goal_col: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            history: History::default(),
            completion: None,
            requested: None,
            first_col: 0,
            cols: 80,
            revision: 0,
            commands: commands::CommandSet::default(),
            typing: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        let a = self.anchor?;
        (a != self.cursor).then(|| a.min(self.cursor)..a.max(self.cursor))
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|r| self.text[r].to_owned())
    }

    pub fn popup(&self) -> Option<Popup<'_>> {
        let c = self.completion.as_ref()?;
        Some(Popup {
            items: &c.items,
            selected: c.selected,
            start: c.start,
        })
    }

    /// Where the text starts on screen: the prompt's end column, and the
    /// grid width it wraps at.
    pub fn set_geometry(&mut self, first_col: usize, cols: usize) {
        self.first_col = first_col;
        self.cols = cols.max(2);
    }

    pub fn layout(&self) -> TextLayout {
        layout::layout(&self.text, self.first_col, self.cols)
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    fn push_undo(&mut self) {
        self.undo.push(State {
            text: self.text.clone(),
            cursor: self.cursor,
        });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Replace `range` with `with` and put the caret after it.
    fn edit(&mut self, range: Range<usize>, with: &str, kind: EditKind) {
        if kind == EditKind::Other || self.last_edit != Some(kind) {
            self.push_undo();
        }
        self.redo.clear();
        self.text.replace_range(range.clone(), with);
        self.cursor = range.start + with.len();
        self.anchor = None;
        self.goal_col = None;
        self.last_edit = Some(kind);
        self.completion = None;
        self.requested = None;
        self.history.reset();
        self.changed();
    }

    /// Insert typed, pasted or typeahead text, replacing the selection.
    pub fn insert(&mut self, text: &str) {
        self.accept_completion();
        let text = normalize_newlines(text);
        if text.is_empty() {
            return;
        }
        let single = next_boundary(&text, 0) == text.len();
        let kind = if single && !text.chars().all(char::is_whitespace) {
            EditKind::Typing
        } else {
            EditKind::Other
        };
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        self.edit(range, &text, kind);
    }

    /// Paste: like [`insert`](Self::insert), without trailing line breaks
    /// (copying a whole line should not leave an empty one behind).
    pub fn paste(&mut self, text: &str) {
        self.insert(text.trim_end_matches(['\r', '\n']));
    }

    /// Take the text to run; the editor starts empty for the next prompt.
    pub fn submit(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.anchor = None;
        self.goal_col = None;
        self.undo.clear();
        self.redo.clear();
        self.last_edit = None;
        self.completion = None;
        self.requested = None;
        self.history.push(&text);
        self.changed();
        text
    }

    /// The shell found `command` unfinished: take it back and continue it
    /// on a new line.
    pub fn restore_incomplete(&mut self, command: &str) {
        self.history.pop(command);
        // Anything typed after submitting follows on the new line.
        let typed_since = std::mem::take(&mut self.text);
        self.text = format!("{command}\n");
        self.cursor = self.text.len();
        self.text.push_str(&typed_since);
        self.anchor = None;
        self.goal_col = None;
        self.completion = None;
        self.requested = None;
        self.changed();
    }

    fn move_to(&mut self, pos: usize, select: bool) {
        if select {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos.min(self.text.len());
        self.last_edit = None;
        self.changed();
    }

    fn move_horizontal(&mut self, target: usize, select: bool, collapse_to: Option<usize>) {
        self.goal_col = None;
        match (select, collapse_to) {
            // Without Shift, an arrow first collapses the selection.
            (false, Some(edge)) if self.selection().is_some() => self.move_to(edge, false),
            _ => self.move_to(target, select),
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
        self.changed();
    }

    /// Mouse press at `offset`; `extend` (Shift) keeps the anchor.
    pub fn click(&mut self, offset: usize, extend: bool) {
        self.accept_completion();
        self.goal_col = None;
        self.move_to(offset, extend);
    }

    pub fn drag_to(&mut self, offset: usize) {
        self.goal_col = None;
        self.move_to(offset, true);
    }

    /// Double-click: select the word (or run of spaces/punctuation).
    pub fn select_word_at(&mut self, offset: usize) {
        self.accept_completion();
        let offset = offset.min(self.text.len());
        let Some(c) = self.text[offset..]
            .chars()
            .next()
            .or_else(|| self.text[..offset].chars().next_back())
        else {
            return;
        };
        let class = char_class(c);
        let start = self.text[..offset]
            .char_indices()
            .rev()
            .take_while(|&(_, ch)| char_class(ch) == class)
            .last()
            .map_or(offset, |(i, _)| i);
        let end = self.text[offset..]
            .char_indices()
            .find(|&(_, ch)| char_class(ch) != class)
            .map_or(self.text.len(), |(i, _)| offset + i);
        self.anchor = Some(start);
        self.cursor = end;
        self.goal_col = None;
        self.changed();
    }

    fn word_left(&self, from: usize) -> usize {
        let mut chars = self.text[..from].char_indices().rev().peekable();
        while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
        let Some(&(_, first)) = chars.peek() else {
            return 0;
        };
        let class = char_class(first);
        let mut pos = from;
        while let Some((i, _)) = chars.next_if(|&(_, c)| char_class(c) == class) {
            pos = i;
        }
        pos
    }

    fn word_right(&self, from: usize) -> usize {
        let rest = &self.text[from..];
        let mut chars = rest.char_indices().peekable();
        if let Some(&(_, first)) = chars.peek()
            && !first.is_whitespace()
        {
            let class = char_class(first);
            while chars.next_if(|&(_, c)| char_class(c) == class).is_some() {}
        }
        while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
        chars.peek().map_or(self.text.len(), |&(i, _)| from + i)
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i)
    }

    fn delete(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.edit(range, "", EditKind::Other);
        }
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let cur = State {
                text: std::mem::replace(&mut self.text, prev.text),
                cursor: self.cursor,
            };
            self.redo.push(cur);
            self.after_history_jump(prev.cursor);
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let cur = State {
                text: std::mem::replace(&mut self.text, next.text),
                cursor: self.cursor,
            };
            self.undo.push(cur);
            self.after_history_jump(next.cursor);
        }
    }

    fn after_history_jump(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.text.len());
        self.anchor = None;
        self.goal_col = None;
        self.last_edit = None;
        self.completion = None;
        self.requested = None;
        self.changed();
    }

    /// Replace the whole text with a history entry (undoable).
    fn show_history(&mut self, entry: String) {
        self.push_undo();
        self.text = entry;
        self.cursor = self.text.len();
        self.anchor = None;
        self.last_edit = None;
        self.completion = None;
        self.requested = None;
        self.changed();
    }

    fn vertical(&mut self, down: bool, select: bool) {
        let layout = self.layout();
        let col = *self.goal_col.get_or_insert(layout.position(self.cursor).1);
        if let Some(pos) = layout.vertical(self.cursor, down, col) {
            self.move_to(pos, select);
            return;
        }
        if select {
            let edge = if down { self.text.len() } else { 0 };
            self.move_to(edge, true);
            return;
        }
        // Past the first/last row: browse history.
        let entry = if down {
            self.history.next(&self.text)
        } else {
            self.history.previous(&self.text)
        };
        if let Some(entry) = entry {
            self.show_history(entry);
            // On the first line, so the next Up keeps browsing instead of
            // walking through a multi-line entry.
            if !down {
                self.cursor = self.line_end(0);
            }
        }
        self.goal_col = None;
    }

    fn request_completion(&mut self) -> Action {
        self.requested = Some(State {
            text: self.text.clone(),
            cursor: self.cursor,
        });
        Action::Complete {
            text: self.text.clone(),
            cursor_utf16: utf16_len(&self.text[..self.cursor]),
        }
    }

    /// Apply a completion reply. Replies for text that has changed since
    /// the request are dropped. Returns whether anything changed.
    pub fn apply_completions(&mut self, c: Completions) -> bool {
        let Some(req) = self.requested.take() else {
            return false;
        };
        if req.text != self.text || req.cursor != self.cursor || c.items.is_empty() {
            return false;
        }
        let start = byte_from_utf16(&self.text, c.replacement_index);
        let end =
            byte_from_utf16(&self.text, c.replacement_index + c.replacement_length).max(start);
        let before = State {
            text: self.text.clone(),
            cursor: self.cursor,
        };
        self.push_undo();
        self.text.replace_range(start..end, &c.items[0].text);
        let end = start + c.items[0].text.len();
        self.cursor = end;
        self.anchor = None;
        self.goal_col = None;
        self.last_edit = None;
        self.history.reset();
        if c.items.len() > 1 {
            self.completion = Some(Completion {
                start,
                end,
                items: c.items,
                selected: 0,
                before,
            });
        }
        self.changed();
        true
    }

    fn cycle_completion(&mut self, delta: isize) {
        let Some(c) = self.completion.as_mut() else {
            return;
        };
        let n = c.items.len() as isize;
        c.selected = (c.selected as isize + delta).rem_euclid(n) as usize;
        let item = &c.items[c.selected].text;
        self.text.replace_range(c.start..c.end, item);
        c.end = c.start + item.len();
        self.cursor = c.end;
        self.changed();
    }

    fn accept_completion(&mut self) {
        if self.completion.take().is_some() {
            self.changed();
        }
    }

    fn cancel_completion(&mut self) {
        if let Some(c) = self.completion.take() {
            self.undo.pop();
            self.text = c.before.text;
            self.cursor = c.before.cursor;
            self.changed();
        }
    }

    pub fn key(&mut self, code: KeyCode, m: Modifiers) -> Action {
        if m.super_key {
            return Action::Ignored;
        }
        let ctrl = m.ctrl && !m.alt;
        let plain = !m.ctrl && !m.alt;
        let shift = m.shift;

        if self.completion.is_some() {
            match code {
                KeyCode::Tab if plain => {
                    self.cycle_completion(if shift { -1 } else { 1 });
                    return Action::Handled;
                }
                KeyCode::Down if plain && !shift => {
                    self.cycle_completion(1);
                    return Action::Handled;
                }
                KeyCode::Up if plain && !shift => {
                    self.cycle_completion(-1);
                    return Action::Handled;
                }
                KeyCode::Enter if plain && !shift => {
                    self.accept_completion();
                    return Action::Handled;
                }
                KeyCode::Escape if plain => {
                    self.cancel_completion();
                    return Action::Handled;
                }
                _ => self.accept_completion(),
            }
        }

        let sel = self.selection();
        match code {
            KeyCode::Enter if plain && !shift => Action::Submit(self.submit()),
            KeyCode::Enter if !m.alt => {
                self.insert("\n");
                Action::Handled
            }
            KeyCode::Tab if plain && !shift => self.request_completion(),
            KeyCode::Space if ctrl && !shift => self.request_completion(),
            KeyCode::Tab if plain => Action::Handled,
            KeyCode::Escape if plain => {
                if sel.is_some() {
                    self.anchor = None;
                    self.changed();
                } else if !self.text.is_empty() {
                    self.delete(0..self.text.len());
                }
                Action::Handled
            }
            KeyCode::Backspace if !m.alt => {
                let range = match sel {
                    Some(r) => r,
                    None if ctrl => self.word_left(self.cursor)..self.cursor,
                    None => prev_boundary(&self.text, self.cursor)..self.cursor,
                };
                self.delete(range);
                Action::Handled
            }
            KeyCode::Delete if !m.alt => {
                let range = match sel {
                    Some(r) => r,
                    None if ctrl => self.cursor..self.word_right(self.cursor),
                    None => self.cursor..next_boundary(&self.text, self.cursor),
                };
                self.delete(range);
                Action::Handled
            }
            KeyCode::Left if !m.alt => {
                let to = if ctrl {
                    self.word_left(self.cursor)
                } else {
                    prev_boundary(&self.text, self.cursor)
                };
                self.move_horizontal(to, shift, sel.map(|r| r.start));
                Action::Handled
            }
            KeyCode::Right if !m.alt => {
                let to = if ctrl {
                    self.word_right(self.cursor)
                } else {
                    next_boundary(&self.text, self.cursor)
                };
                self.move_horizontal(to, shift, sel.map(|r| r.end));
                Action::Handled
            }
            KeyCode::Home if !m.alt => {
                let to = if ctrl {
                    0
                } else {
                    self.line_start(self.cursor)
                };
                self.move_horizontal(to, shift, None);
                Action::Handled
            }
            KeyCode::End if !m.alt => {
                let to = if ctrl {
                    self.text.len()
                } else {
                    self.line_end(self.cursor)
                };
                self.move_horizontal(to, shift, None);
                Action::Handled
            }
            KeyCode::Up if plain => {
                self.vertical(false, shift);
                Action::Handled
            }
            KeyCode::Down if plain => {
                self.vertical(true, shift);
                Action::Handled
            }
            KeyCode::PageUp if plain && !shift => Action::ScrollPage(-1),
            KeyCode::PageDown if plain && !shift => Action::ScrollPage(1),
            KeyCode::Char(c) if ctrl => self.ctrl_char(c, shift, sel),
            _ => Action::Ignored,
        }
    }

    fn ctrl_char(&mut self, c: char, shift: bool, sel: Option<Range<usize>>) -> Action {
        match (c, shift) {
            ('a', false) => {
                self.select_all();
                Action::Handled
            }
            ('c', false) => match sel {
                Some(r) => Action::Copy(self.text[r].to_owned()),
                None => {
                    // Like Ctrl+C at a shell prompt: abandon the line.
                    self.delete(0..self.text.len());
                    Action::Handled
                }
            },
            ('x', false) => match sel {
                Some(r) => {
                    let cut = self.text[r.clone()].to_owned();
                    self.delete(r);
                    Action::Copy(cut)
                }
                None => Action::Handled,
            },
            ('v', false) => Action::Paste,
            ('z', false) => {
                self.undo();
                Action::Handled
            }
            ('y', false) | ('z', true) => {
                self.redo();
                Action::Handled
            }
            ('l', false) => Action::PassThrough,
            _ => Action::Ignored,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn next_boundary(s: &str, at: usize) -> usize {
    GraphemeCursor::new(at, s.len(), true)
        .next_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(s.len())
}

pub fn prev_boundary(s: &str, at: usize) -> usize {
    GraphemeCursor::new(at, s.len(), true)
        .prev_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(0)
}

pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// Byte offset of UTF-16 position `units` (clamped to the text).
pub fn byte_from_utf16(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(ctrl: bool, shift: bool) -> Modifiers {
        Modifiers {
            ctrl,
            shift,
            ..Modifiers::default()
        }
    }

    const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        super_key: false,
    };

    fn typed(s: &str) -> Editor {
        let mut e = Editor::new();
        for g in unicode_segmentation::UnicodeSegmentation::graphemes(s, true) {
            e.insert(g);
        }
        e
    }

    #[test]
    fn typing_and_grapheme_deletion() {
        let mut e = typed("ae\u{301}👍🏽");
        assert_eq!(e.text(), "ae\u{301}👍🏽");
        e.key(KeyCode::Backspace, NONE);
        assert_eq!(e.text(), "ae\u{301}");
        e.key(KeyCode::Left, NONE);
        assert_eq!(e.cursor(), 1);
        e.key(KeyCode::Delete, NONE);
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn word_motion_and_deletion() {
        let mut e = typed("git commit -m msg");
        e.key(KeyCode::Left, m(true, false));
        assert_eq!(e.cursor(), 14);
        e.key(KeyCode::Left, m(true, false));
        assert_eq!(e.cursor(), 12);
        e.key(KeyCode::Left, m(true, false));
        assert_eq!(e.cursor(), 11, "punctuation is its own word");
        e.key(KeyCode::Left, m(true, false));
        assert_eq!(e.cursor(), 4);
        e.key(KeyCode::Right, m(true, false));
        assert_eq!(e.cursor(), 11);
        e.key(KeyCode::End, NONE);
        e.key(KeyCode::Backspace, m(true, false));
        assert_eq!(e.text(), "git commit -m ");
        e.key(KeyCode::Home, NONE);
        e.key(KeyCode::Delete, m(true, false));
        assert_eq!(e.text(), "commit -m ");
    }

    #[test]
    fn shift_selection_replace_and_collapse() {
        let mut e = typed("hello world");
        e.key(KeyCode::Left, m(true, true));
        assert_eq!(e.selected_text().as_deref(), Some("world"));
        e.insert("there");
        assert_eq!(e.text(), "hello there");
        e.key(KeyCode::Home, m(false, true));
        assert_eq!(e.selection(), Some(0..11));
        e.key(KeyCode::Right, NONE);
        assert_eq!((e.cursor(), e.selection()), (11, None));
    }

    #[test]
    fn undo_groups_words_and_redo() {
        let mut e = typed("ls -la");
        e.key(KeyCode::Char('z'), m(true, false));
        assert_eq!(e.text(), "ls ", "the last word undoes as one step");
        e.key(KeyCode::Char('z'), m(true, false));
        assert_eq!(e.text(), "ls");
        e.key(KeyCode::Char('z'), m(true, false));
        assert_eq!(e.text(), "");
        e.key(KeyCode::Char('y'), m(true, false));
        e.key(KeyCode::Char('z'), m(true, true));
        assert_eq!(e.text(), "ls ");
    }

    #[test]
    fn copy_cut_paste_and_ctrl_c() {
        let mut e = typed("abc");
        e.key(KeyCode::Char('a'), m(true, false));
        assert_eq!(
            e.key(KeyCode::Char('c'), m(true, false)),
            Action::Copy("abc".into())
        );
        assert_eq!(
            e.key(KeyCode::Char('x'), m(true, false)),
            Action::Copy("abc".into())
        );
        assert_eq!(e.text(), "");
        assert_eq!(e.key(KeyCode::Char('v'), m(true, false)), Action::Paste);
        e.paste("one\r\ntwo\r\n");
        assert_eq!(e.text(), "one\ntwo");
        // Ctrl+C without a selection abandons the line.
        assert_eq!(e.key(KeyCode::Char('c'), m(true, false)), Action::Handled);
        assert_eq!(e.text(), "");
        assert_eq!(
            e.key(KeyCode::Char('l'), m(true, false)),
            Action::PassThrough
        );
        assert_eq!(e.key(KeyCode::Char('q'), NONE), Action::Ignored);
    }

    #[test]
    fn enter_submits_and_shift_enter_adds_a_line() {
        let mut e = typed("if ($x) {");
        assert_eq!(e.key(KeyCode::Enter, m(false, true)), Action::Handled);
        e.insert("y");
        assert_eq!(e.text(), "if ($x) {\ny");
        assert_eq!(
            e.key(KeyCode::Enter, NONE),
            Action::Submit("if ($x) {\ny".into())
        );
        assert_eq!(e.text(), "");
        e.key(KeyCode::Up, NONE);
        assert_eq!(e.text(), "if ($x) {\ny");
    }

    #[test]
    fn incomplete_command_comes_back_with_a_new_line() {
        let mut e = typed("if ($x) {");
        let Action::Submit(cmd) = e.key(KeyCode::Enter, NONE) else {
            panic!()
        };
        e.insert("a");
        e.restore_incomplete(&cmd);
        assert_eq!(e.text(), "if ($x) {\na");
        assert_eq!(e.cursor(), "if ($x) {\n".len());
        // Not in history until it actually runs.
        e.key(KeyCode::Char('a'), m(true, false));
        e.key(KeyCode::Delete, NONE);
        e.key(KeyCode::Up, NONE);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn up_down_move_lines_before_browsing_history() {
        let mut e = Editor::new();
        e.history.load(vec!["older".into(), "newest".into()]);
        e.insert("a\nbc");
        e.key(KeyCode::Up, NONE);
        assert_eq!((e.text(), e.cursor()), ("a\nbc", 1));
        e.key(KeyCode::Up, NONE);
        // Prefix "a\nbc" matches nothing: the text stays.
        assert_eq!(e.text(), "a\nbc");

        let mut e = Editor::new();
        e.history.load(vec!["older".into(), "newest".into()]);
        e.key(KeyCode::Up, NONE);
        assert_eq!(e.text(), "newest");
        e.key(KeyCode::Up, NONE);
        assert_eq!(e.text(), "older");
        e.key(KeyCode::Down, NONE);
        e.key(KeyCode::Down, NONE);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn completion_cycles_and_cancels() {
        let mut e = typed("ls C:\\Win");
        let Action::Complete { text, cursor_utf16 } = e.key(KeyCode::Tab, NONE) else {
            panic!()
        };
        assert_eq!((text.as_str(), cursor_utf16), ("ls C:\\Win", 9));
        let items = vec![
            CompletionItem::new("C:\\Windows", "Windows"),
            CompletionItem::new("C:\\WinSxS", "WinSxS"),
        ];
        assert!(e.apply_completions(Completions {
            replacement_index: 3,
            replacement_length: 6,
            items,
        }));
        assert_eq!(e.text(), "ls C:\\Windows");
        assert_eq!(e.popup().unwrap().start, 3);
        e.key(KeyCode::Tab, NONE);
        assert_eq!(e.text(), "ls C:\\WinSxS");
        e.key(KeyCode::Tab, m(false, true));
        assert_eq!(e.text(), "ls C:\\Windows");
        e.key(KeyCode::Escape, NONE);
        assert_eq!(e.text(), "ls C:\\Win");
        assert!(e.popup().is_none());
        // Undo history is not left with the completion step.
        e.key(KeyCode::Char('z'), m(true, false));
        assert_ne!(e.text(), "ls C:\\Windows");
    }

    #[test]
    fn completion_accept_and_stale_replies() {
        let mut e = typed("Get-Ch");
        e.key(KeyCode::Tab, NONE);
        e.insert("x");
        // The text changed since the request: the reply is dropped.
        assert!(!e.apply_completions(Completions {
            replacement_index: 0,
            replacement_length: 6,
            items: vec![CompletionItem::new("Get-ChildItem", "Get-ChildItem")],
        }));
        assert_eq!(e.text(), "Get-Chx");

        let mut e = typed("é Get");
        e.key(KeyCode::Tab, NONE);
        assert!(e.apply_completions(Completions {
            // UTF-16 offsets: "é " is two units.
            replacement_index: 2,
            replacement_length: 3,
            items: vec![
                CompletionItem::new("Get-Alias", "Get-Alias"),
                CompletionItem::new("Get-Date", "Get-Date"),
            ],
        }));
        assert_eq!(e.text(), "é Get-Alias");
        // Enter accepts without running; typing also accepts.
        assert_eq!(e.key(KeyCode::Enter, NONE), Action::Handled);
        assert!(e.popup().is_none());
        e.insert(" ");
        assert_eq!(e.text(), "é Get-Alias ");
    }

    #[test]
    fn mouse_selection() {
        let mut e = typed("echo hello-world");
        e.select_word_at(7);
        assert_eq!(e.selected_text().as_deref(), Some("hello"));
        e.click(2, false);
        e.drag_to(9);
        assert_eq!(e.selected_text().as_deref(), Some("ho hell"));
        e.click(16, true);
        assert_eq!(e.selected_text().as_deref(), Some("ho hello-world"));
        e.select_word_at(16);
        assert_eq!(e.selected_text().as_deref(), Some("world"));
    }

    #[test]
    fn escape_clears_selection_then_text() {
        let mut e = typed("abc");
        e.select_all();
        e.key(KeyCode::Escape, NONE);
        assert_eq!((e.text(), e.selection()), ("abc", None));
        e.key(KeyCode::Escape, NONE);
        assert_eq!(e.text(), "");
        e.key(KeyCode::Char('z'), m(true, false));
        assert_eq!(e.text(), "abc");
    }

    #[test]
    fn utf16_conversions() {
        let s = "a😀b";
        assert_eq!(utf16_len(s), 4);
        assert_eq!(byte_from_utf16(s, 1), 1);
        assert_eq!(byte_from_utf16(s, 3), 5);
        assert_eq!(byte_from_utf16(s, 99), s.len());
    }
}
