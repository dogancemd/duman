//! A one-line text box for the settings page (profile names, commands,
//! folders). The value is committed on Enter or when the box loses focus,
//! never per keystroke, so half-typed values are not saved; Esc puts the
//! last committed value back.

use std::cell::Cell;
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Render,
    SharedString, Subscription, UTF16Selection, Window, canvas, div, prelude::*, px,
};

use crate::theme;

#[derive(Clone, Debug)]
pub enum TextFieldEvent {
    /// The text after Enter or losing focus, when it changed.
    Commit(String),
}

pub struct TextField {
    focus_handle: FocusHandle,
    text: String,
    /// Last committed (or set) value; Esc returns to it.
    committed: String,
    /// Byte offset of the caret in `text`.
    caret: usize,
    /// Ctrl+A: the next edit replaces everything.
    all_selected: bool,
    /// IME composition, shown at the caret until committed.
    marked: Option<String>,
    placeholder: SharedString,
    bounds: Cell<Option<Bounds<Pixels>>>,
    _blur: Subscription,
}

impl TextField {
    pub fn new(
        text: impl Into<String>,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = text.into();
        let focus_handle = cx.focus_handle();
        let blur = cx.on_blur(&focus_handle, window, |this, _, cx| this.commit(cx));
        Self {
            focus_handle,
            caret: text.len(),
            committed: text.clone(),
            text,
            all_selected: false,
            marked: None,
            placeholder: placeholder.into(),
            bounds: Cell::new(None),
            _blur: blur,
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Replace the value from outside (not while the user is typing).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.text == text && self.committed == text {
            return;
        }
        self.text = text.to_owned();
        self.committed = self.text.clone();
        self.caret = self.text.len();
        self.all_selected = false;
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        self.all_selected = false;
        self.marked = None;
        if self.text != self.committed {
            self.committed = self.text.clone();
            cx.emit(TextFieldEvent::Commit(self.text.clone()));
        }
        cx.notify();
    }

    fn insert(&mut self, s: &str) {
        // One line: pasted line breaks become spaces.
        let s: String = s
            .chars()
            .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        if self.all_selected {
            self.text.clear();
            self.caret = 0;
            self.all_selected = false;
        }
        self.text.insert_str(self.caret, &s);
        self.caret += s.len();
    }

    fn prev_boundary(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |c| self.caret + c.len_utf8())
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = &k.modifiers;
        let ctrl = m.control && !m.alt;
        let handled = match k.key.as_str() {
            "enter" => {
                self.commit(cx);
                true
            }
            "escape" => {
                // Unchanged: let Esc close the page as usual.
                if self.text == self.committed && !self.all_selected {
                    return;
                }
                self.text = self.committed.clone();
                self.caret = self.text.len();
                self.all_selected = false;
                true
            }
            "backspace" => {
                if self.all_selected {
                    self.text.clear();
                    self.caret = 0;
                    self.all_selected = false;
                } else if self.caret > 0 {
                    let start = if ctrl { 0 } else { self.prev_boundary() };
                    self.text.replace_range(start..self.caret, "");
                    self.caret = start;
                }
                true
            }
            "delete" => {
                if self.all_selected {
                    self.text.clear();
                    self.caret = 0;
                    self.all_selected = false;
                } else {
                    let end = self.next_boundary();
                    self.text.replace_range(self.caret..end, "");
                }
                true
            }
            "left" => {
                self.all_selected = false;
                self.caret = if ctrl { 0 } else { self.prev_boundary() };
                true
            }
            "right" => {
                self.all_selected = false;
                self.caret = if ctrl {
                    self.text.len()
                } else {
                    self.next_boundary()
                };
                true
            }
            "home" => {
                self.all_selected = false;
                self.caret = 0;
                true
            }
            "end" => {
                self.all_selected = false;
                self.caret = self.text.len();
                true
            }
            "a" if ctrl && !m.shift => {
                self.all_selected = !self.text.is_empty();
                true
            }
            "c" if ctrl => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()));
                true
            }
            "v" if ctrl => {
                self.paste(cx);
                true
            }
            "insert" if m.shift => {
                self.paste(cx);
                true
            }
            "tab" => return,
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.insert(&text);
        }
    }

    fn utf16_len(s: &str) -> usize {
        s.encode_utf16().count()
    }
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.marked.clone()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_deref().map_or(0, Self::utf16_len);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_deref().map(|t| 0..Self::utf16_len(t))
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.insert(text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.bounds.get()
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let entity = cx.entity();
        let focus = self.focus_handle.clone();
        let input = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                entity.read(cx).bounds.set(Some(bounds));
                if focus.is_focused(window) {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                }
            },
        )
        .absolute()
        .inset_0();

        let caret = div().w(px(1.5)).h(px(16.)).bg(theme::accent());
        let content = if self.text.is_empty() && self.marked.is_none() && !focused {
            div()
                .text_color(theme::text_muted())
                .child(self.placeholder.clone())
        } else if self.all_selected && focused {
            div().child(
                div()
                    .bg(theme::accent())
                    .text_color(theme::accent_text())
                    .child(self.text.clone()),
            )
        } else {
            let (before, after) = self.text.split_at(self.caret);
            div()
                .flex()
                .items_center()
                .text_color(theme::text())
                .child(before.to_owned())
                .children(self.marked.clone().map(|m| div().underline().child(m)))
                .when(focused, |d| d.child(caret))
                .child(after.to_owned())
        };
        div()
            .id("text-field")
            .key_context("TextField")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle);
                    cx.notify();
                }),
            )
            .relative()
            .flex()
            .items_center()
            .h(px(28.))
            .w_full()
            .min_w(px(220.))
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(if focused {
                theme::accent()
            } else {
                theme::border()
            })
            .bg(theme::chrome_bg())
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_text()
            .child(content)
            .child(input)
    }
}
