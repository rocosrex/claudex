//! A one-line text field with input method support, used for searching.
//! The caret is always at the end.

use crate::terminal::view::{Copy, Paste, SelectAll};
use crate::{hangul, palette};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::ops::Range;

pub enum FieldEvent {
    Changed,
    Entered,
    /// Up, and towards older output
    Older,
    /// Down
    Newer,
    Closed,
}

pub struct Field {
    focus: FocusHandle,
    text: String,
    preedit: String,
    /// Typing replaces the text
    selected: bool,
    caret: Bounds<Pixels>,
}

impl EventEmitter<FieldEvent> for Field {}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Field {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { focus: cx.focus_handle(), text: String::new(), preedit: String::new(), selected: false, caret: Bounds::default() }
    }

    /// Everything shown, including the syllable being composed.
    pub fn text(&self) -> String {
        format!("{}{}", self.text, self.preedit)
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.commit();
        self.selected = !self.text.is_empty();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.preedit.clear();
        self.selected = false;
        cx.notify();
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.clear(cx);
        self.text = hangul::compose(text).into_owned();
    }

    pub fn commit(&mut self) {
        self.text.push_str(&std::mem::take(&mut self.preedit));
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.selected) {
            self.text.clear();
        }
        self.text.extend(hangul::compose(text).chars().filter(|c| !c.is_control()));
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        match key.key.as_str() {
            // Up to whoever has several fields
            "tab" if !key.modifiers.control => return,
            "escape" => cx.emit(FieldEvent::Closed),
            "enter" if key.modifiers.shift => cx.emit(FieldEvent::Newer),
            "enter" => cx.emit(FieldEvent::Entered),
            "up" => cx.emit(FieldEvent::Older),
            "down" => cx.emit(FieldEvent::Newer),
            "backspace" => {
                if std::mem::take(&mut self.selected) || key.modifiers.platform || key.modifiers.alt {
                    self.text.clear();
                } else {
                    self.text.pop(); // composed, so this is a whole syllable
                }
                self.changed(cx);
            }
            // Text arrives through the input method
            _ if key.key_char.is_some() && !key.modifiers.control && !key.modifiers.platform => return,
            _ if key.modifiers.platform => return,
            _ => {}
        }
        cx.stop_propagation();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()));
        } else {
            cx.propagate(); // the match in the terminal
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.commit();
            self.insert(text.trim_end_matches(['\r', '\n']), cx);
        }
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let accent = rgb(palette::theme().accent);
        let (field, focus) = (cx.entity(), self.focus.clone());
        let caret = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                field.update(cx, |f, _| f.caret = bounds);
                window.handle_input(&focus, ElementInputHandler::new(bounds, field.clone()), cx);
                if focused {
                    window.paint_quad(fill(bounds, accent));
                }
            },
        );
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|f, _: &SelectAll, _, cx| f.select_all(cx)))
            .size_full()
            .flex()
            // Keeps the caret in view when the text is too long
            .justify_end()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .min_w_full()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    // Spaces at the end would otherwise have no width
                    .child(div().when(self.selected, |s| s.bg(rgba(palette::theme().selection))).child(self.text.replace(' ', "\u{a0}")))
                    .child(div().border_b_2().border_color(if self.preedit.is_empty() { transparent_black() } else { accent.into() }).child(self.preedit.clone()))
                    .child(caret.flex_none().w(px(1.5)).h(px(16.))),
            )
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let units: Vec<u16> = self.preedit.encode_utf16().collect();
        let end = range.end.min(units.len());
        let range = range.start.min(end)..end;
        adjusted.replace(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.preedit.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.preedit.is_empty()).then(|| 0..self.preedit.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.commit();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.clear();
        self.insert(text, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.clear();
        self.insert("", cx);
        self.preedit = text.to_string();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
