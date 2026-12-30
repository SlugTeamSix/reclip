//! Single-line input for clip search and rename. The editor uses UTF-8 byte
//! offsets internally, grapheme boundaries for commands, and UTF-16 for IMEs.
use std::{borrow::Cow, ops::Range};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Role, ShapedLine,
    SharedString, TextAlign, TextRun, UTF16Selection, Window, canvas, div, fill, point, prelude::*,
    px, rgb, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::{MUTED, TEXT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    Changed,
    Submit,
    Cancel,
}

// Give long names room for correction, but bound layout and undo memory
// even if somebody pastes an entire document.
const MAX_BYTES: usize = 4096;
const MAX_UNDO: usize = 32;

fn single_line(input: &str, budget: usize) -> Cow<'_, str> {
    let input = &input[..input.floor_char_boundary(budget.min(input.len()))];
    if !input.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Cow::Borrowed(input);
    }
    Cow::Owned(
        input
            .replace("\r\n", " ")
            .replace(['\t', '\r', '\n', '\u{2028}', '\u{2029}'], " ")
            .chars()
            .filter(|c| !c.is_control())
            .collect(),
    )
}

fn to_utf16(text: &str, bytes: Range<usize>) -> Range<usize> {
    let start = text[..bytes.start].encode_utf16().count();
    start..start + text[bytes].encode_utf16().count()
}

fn to_bytes(text: &str, range: Range<usize>) -> Range<usize> {
    // Clamp out-of-date offsets and never split a surrogate pair.
    let offset = |target: usize, round_up: bool| {
        let mut units = 0;
        for (byte, c) in text.char_indices() {
            if units == target {
                return byte;
            }
            units += c.len_utf16();
            if units > target {
                return if round_up { byte + c.len_utf8() } else { byte };
            }
        }
        text.len()
    };
    let start = offset(range.start, false);
    start..if range.is_empty() {
        start
    } else {
        offset(range.end, true)
    }
}

#[derive(Clone, Default)]
struct Line {
    text: String,
    anchor: usize,
    head: usize,
}

impl Line {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn move_to(&mut self, at: usize, extend: bool) {
        self.head = at;
        if !extend {
            self.anchor = at;
        }
    }

    fn step(&self, right: bool, by_word: bool) -> usize {
        fn adjacent(
            mut indices: impl DoubleEndedIterator<Item = usize>,
            at: usize,
            end: usize,
            right: bool,
        ) -> usize {
            if right {
                indices.find(|&pos| pos > at).unwrap_or(end)
            } else {
                indices.rfind(|&pos| pos < at).unwrap_or(0)
            }
        }
        if by_word {
            let words = self
                .text
                .split_word_bound_indices()
                .filter_map(|(pos, word)| (!word.trim().is_empty()).then_some(pos));
            adjacent(words, self.head, self.text.len(), right)
        } else {
            let chars = self.text.grapheme_indices(true).map(|(pos, _)| pos);
            adjacent(chars, self.head, self.text.len(), right)
        }
    }

    fn click(&mut self, at: usize, shift: bool, clicks: usize) {
        let at = at.min(self.text.len());
        match clicks {
            2 => {
                let (start, word) = self
                    .text
                    .split_word_bound_indices()
                    .rfind(|(start, _)| *start <= at)
                    .unwrap_or((0, ""));
                self.anchor = start;
                self.head = start + word.len();
            }
            3.. => {
                self.anchor = 0;
                self.head = self.text.len();
            }
            _ => {
                let at = if at == self.text.len() {
                    at
                } else {
                    self.text
                        .grapheme_indices(true)
                        .rfind(|(i, _)| *i <= at)
                        .map_or(0, |(i, _)| i)
                };
                self.move_to(at, shift);
            }
        }
    }
}

#[derive(Default)]
struct Edits {
    line: Line,
    marked: Option<Range<usize>>,
    undo: Vec<Line>,
    redo: Vec<Line>,
}

impl Edits {
    fn replace(
        &mut self,
        utf16: Option<Range<usize>>,
        input: &str,
        composing: bool,
        selected: Option<Range<usize>>,
    ) -> bool {
        let line = &mut self.line;
        let range = utf16
            .map(|r| to_bytes(&line.text, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| line.selection());
        let text = single_line(input, MAX_BYTES - (line.text.len() - range.len()));
        if !input.is_empty() && text.is_empty() {
            return false;
        }
        let changed = &line.text[range.clone()] != text.as_ref();
        if changed && self.marked.is_none() {
            if self.undo.len() == MAX_UNDO {
                self.undo.remove(0);
            }
            self.undo.push(line.clone());
            self.redo.clear();
        }
        let start = range.start;
        let end = start + text.len();
        line.text.replace_range(range, &text);
        self.marked = (composing && !text.is_empty()).then_some(start..end);
        if let Some(selection) = selected {
            let bytes = to_bytes(&text, selection);
            line.anchor = start + bytes.start;
            line.head = start + bytes.end;
        } else {
            line.move_to(end, false);
        }
        changed
    }

    fn history(&mut self, redo: bool) -> bool {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(line) = from.pop() else { return false };
        to.push(std::mem::replace(&mut self.line, line));
        self.marked = None;
        true
    }
}

struct Layout {
    line: ShapedLine,
    left: Pixels,
}

pub struct TextInput {
    focus: FocusHandle,
    placeholder: &'static str,
    edit: Edits,
    layout: Option<Layout>,
    offset: Pixels,
    dragging: bool,
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            placeholder,
            edit: Edits::default(),
            offset: px(0.),
            layout: None,
            dragging: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.edit.line.text
    }

    pub fn set_text(&mut self, value: String, cx: &mut Context<Self>) {
        let text = single_line(&value, MAX_BYTES).into_owned();
        let changed = self.text() != text;
        self.edit = Edits {
            line: Line {
                anchor: text.len(),
                head: text.len(),
                text,
            },
            ..Default::default()
        };
        self.offset = px(0.);
        self.dragging = false;
        if changed {
            cx.emit(InputEvent::Changed);
        }
        cx.notify();
    }

    pub fn focus(&mut self, select_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if select_all {
            self.edit.marked = None;
            self.edit.line.anchor = 0;
            self.edit.line.head = self.text().len();
        }
        self.notify(false, window, cx);
    }

    pub fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn notify(&self, changed: bool, window: &Window, cx: &mut Context<Self>) {
        if changed {
            window.notify_text_input_changed(&self.focus);
            cx.emit(InputEvent::Changed);
        } else {
            window.notify_text_selection_changed(&self.focus);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.edit.marked.is_some() || mods.alt || mods.platform || event.prefer_character_input {
            return;
        }
        let line = &mut self.edit.line;
        let selection = line.selection();
        let mut changed = false;
        match (mods.control, key) {
            (true, "a") => {
                line.anchor = 0;
                line.head = line.text.len();
            }
            (true, "c" | "x" | "insert") | (false, "delete") if mods.control || mods.shift => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        line.text[selection].to_owned(),
                    ));
                    if key == "x" || key == "delete" {
                        changed = self.edit.replace(None, "", false, None);
                    }
                }
            }
            (true, "v") | (false, "insert") if mods.control || mods.shift => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                    && !text.is_empty()
                {
                    changed = self.edit.replace(None, &text, false, None);
                }
            }
            (true, "z" | "y") => changed = self.edit.history(key == "y" || mods.shift),
            (_, "left" | "right") => {
                let right = key == "right";
                let target = if selection.is_empty() || mods.shift || mods.control {
                    line.step(right, mods.control)
                } else if right {
                    selection.end
                } else {
                    selection.start
                };
                line.move_to(target, mods.shift);
            }
            (_, "home" | "end") => {
                let target = if key == "home" { 0 } else { line.text.len() };
                line.move_to(target, mods.shift);
            }
            (_, "backspace" | "delete") => {
                if selection.is_empty() {
                    line.anchor = line.step(key == "delete", mods.control);
                }
                changed = self.edit.replace(None, "", false, None);
            }
            (false, "enter" | "escape") => {
                if !event.is_held {
                    cx.emit(if key == "enter" {
                        InputEvent::Submit
                    } else {
                        InputEvent::Cancel
                    });
                }
            }
            // Plain text, dead keys and AltGr go through the platform input handler.
            _ => return,
        }
        self.notify(changed, window, cx);
        cx.stop_propagation();
        window.prevent_default();
    }

    fn hit(&self, x: Pixels) -> usize {
        if self.text().is_empty() {
            return 0;
        }
        let Some(layout) = &self.layout else {
            return self.text().len();
        };
        layout.line.closest_index_for_x(x - layout.left)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.hit(event.position.x);
        window.focus(&self.focus, cx);
        self.edit.marked = None;
        self.edit
            .line
            .click(at, event.modifiers.shift, event.click_count);
        self.dragging = event.click_count == 1;
        self.notify(false, window, cx);
        cx.stop_propagation();
    }

    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focused(window);
        if !focused {
            self.edit.marked = None;
            self.dragging = false;
        }
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let empty = self.text().is_empty();
        let text: SharedString = if empty {
            self.placeholder.into()
        } else {
            self.edit.line.text.clone().into()
        };
        let style = window.text_style();
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color: rgb(if empty { MUTED } else { TEXT }).into(),
            ..Default::default()
        };
        let line = window.text_system().shape_line(
            text,
            style.font_size.to_pixels(window.rem_size()),
            &[run],
            None,
        );
        let caret = line.x_for_index(self.edit.line.head);
        let visible = (bounds.size.width - px(2.)).max(px(0.));
        self.offset = if focused && !empty {
            self.offset
                .clamp((caret - visible).max(px(0.)), caret)
                .min((line.width() - visible).max(px(0.)))
        } else {
            px(0.)
        };
        let left = bounds.left() - self.offset;
        let top = bounds.center().y - px(8.);
        let paint_span = |range: Range<usize>, y: Pixels, h: Pixels| {
            let x = left + line.x_for_index(range.start);
            let end = left + line.x_for_index(range.end);
            Bounds::new(point(x, y), size((end - x).max(px(1.)), h))
        };
        let selection = self.edit.line.selection();
        if focused && !selection.is_empty() {
            window.paint_quad(fill(paint_span(selection, top, px(16.)), rgb(0x505050)));
        }
        let _ = line.paint(
            point(left, bounds.top()),
            bounds.size.height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
        if focused {
            if let Some(range) = &self.edit.marked {
                window.paint_quad(fill(
                    paint_span(range.clone(), top + px(16.), px(1.)),
                    rgb(MUTED),
                ));
            }
            if self.edit.line.selection().is_empty() {
                window.paint_quad(fill(
                    Bounds::new(point(left + caret, top), size(px(1.5), px(16.))),
                    rgb(TEXT),
                ));
            }
        }
        self.layout = Some(Layout { line, left });
        if self.dragging {
            let view = cx.entity();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    view.update(cx, |field, cx| {
                        if field.dragging && event.dragging() {
                            let at = field.hit(event.position.x);
                            field.edit.line.click(at, true, 1);
                            field.notify(false, window, cx);
                            cx.stop_propagation();
                        }
                    });
                }
            });
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id(&self.focus)
            .track_focus(&self.focus)
            .tab_stop(true)
            .role(Role::TextInput)
            .aria_label(self.placeholder)
            .aria_placeholder(self.placeholder)
            .aria_value(self.edit.line.text.clone())
            .flex_1()
            .min_w(px(0.))
            .min_h(px(19.))
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .capture_any_mouse_up(cx.listener(|field, event: &MouseUpEvent, _, cx| {
                if event.button == MouseButton::Left && field.dragging {
                    field.dragging = false;
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        view.update(cx, |input, cx| input.draw(bounds, window, cx));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = to_bytes(self.text(), range);
        *adjusted = Some(to_utf16(self.text(), bytes.clone()));
        Some(self.text()[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let line = &self.edit.line;
        Some(UTF16Selection {
            range: to_utf16(&line.text, line.selection()),
            reversed: line.head < line.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit.marked.clone().map(|r| to_utf16(self.text(), r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit.marked = None;
        self.notify(false, window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.edit.replace(range, text, false, None);
        self.notify(changed, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.edit.replace(range, text, true, selection);
        self.notify(changed, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let Some(layout) = &self.layout else {
            return Some(bounds);
        };
        let bytes = to_bytes(self.text(), range);
        let x =
            |at| (layout.left + layout.line.x_for_index(at)).clamp(bounds.left(), bounds.right());
        let start = x(bytes.start);
        Some(Bounds::new(
            point(start, bounds.top()),
            size((x(bytes.end) - start).max(px(1.)), bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self
            .text()
            .floor_char_boundary(self.hit(p.x).min(self.text().len()));
        Some(self.text()[..at].encode_utf16().count())
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = to_bytes(self.text(), range);
        self.edit.line.anchor = r.start;
        self.edit.line.head = r.end;
        self.notify(false, window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text().encode_utf16().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_ranges_keep_surrogate_pairs_intact() {
        let text = "A🎤東京";
        assert_eq!(to_bytes(text, 1..3), 1..5);
        assert_eq!(to_bytes(text, 2..3), 1..5);
        assert_eq!(to_bytes(text, 1..2), 1..5);
        assert_eq!(to_bytes(text, 2..2), 1..1);
        assert_eq!(to_bytes(text, 4..usize::MAX), 8..11);
        for (start, _) in text.char_indices() {
            let range = start..text.len();
            assert_eq!(to_bytes(text, to_utf16(text, range.clone())), range);
        }
    }

    #[test]
    fn graphemes_are_atomic_during_selection_and_deletion() {
        let mut line = Line {
            text: "e\u{301}🇯🇵👩‍🚀".into(),
            ..Default::default()
        };
        for segment in ["e\u{301}", "🇯🇵", "👩‍🚀"] {
            let start = line.head;
            line.move_to(line.step(true, false), true);
            assert_eq!(&line.text[start..line.head], segment);
            assert_eq!(line.step(false, false), start);
        }
        line.click(1, false, 1);
        assert_eq!(line.selection(), 0..0);
        let mut edits = Edits {
            line,
            ..Default::default()
        };
        edits.line.anchor = edits.line.step(true, false);
        assert!(edits.replace(None, "", false, None));
        assert_eq!(edits.line.text, "🇯🇵👩‍🚀");
    }

    #[test]
    fn ime_selection_offsets_are_relative_to_the_marked_text() {
        let mut edits = Edits::default();
        edits.replace(None, "🎤 win", false, None);
        edits.replace(Some(3..6), "日本語", true, Some(1..2));
        assert_eq!(&edits.line.text[edits.line.selection()], "本");
        assert_eq!(edits.marked.clone().unwrap(), 5..14);
        edits.replace(None, "🎮日", true, Some(2..2));
        assert_eq!(edits.line.head, 9);
        edits.replace(None, "Tokyo", false, None);
        assert_eq!(edits.line.text, "🎤 Tokyo");
        assert!(edits.marked.is_none());
        assert!(edits.history(false));
        assert_eq!(edits.line.text, "🎤 win");
        assert!(edits.history(true));
        assert_eq!(edits.line.text, "🎤 Tokyo");
    }

    #[test]
    fn paste_keeps_a_single_bounded_line_and_history() {
        let mut edits = Edits::default();
        edits.replace(None, "A\r\nB\nC\tD\u{2028}E\0", false, None);
        assert_eq!(edits.line.text, "A B C D E");
        assert!(edits.history(false));
        for _ in 0..50 {
            edits.replace(None, "f", false, None);
        }
        assert!(!edits.history(true));
        assert_eq!(edits.undo.len(), MAX_UNDO);
        edits.replace(None, &"🎥".repeat(MAX_BYTES), false, None);
        assert!(edits.line.text.len() <= MAX_BYTES);
        assert!(edits.line.text.ends_with('🎥'));
        let before = edits.line.text.clone();
        assert!(!edits.replace(None, "🎥", false, None));
        assert_eq!(edits.line.text, before);
    }

    #[test]
    fn words_and_reversed_selection_keep_the_original_anchor() {
        let mut line = Line {
            text: "high   score".into(),
            ..Default::default()
        };
        line.click(8, false, 2);
        assert_eq!(line.selection(), 7..12);
        line.move_to(line.step(false, true), false);
        assert_eq!(line.head, 7);
        line.move_to(line.step(false, true), true);
        assert_eq!(line.selection(), 0..7);
        assert!(line.head < line.anchor);
        line.move_to(line.step(true, true), true);
        assert_eq!(line.selection(), 7..7);
    }
}
