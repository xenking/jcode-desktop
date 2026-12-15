use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, HighlightStyle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, StyledText,
    TextInputAction, TextInputConfiguration, TextLayout, UTF16Selection, Window, canvas, div, fill,
    prelude::*, px, rgb, size,
};
use std::ops::Range;

use crate::text_field::{
    FieldSelection, byte_to_utf16, clicked_word_range, next_grapheme_boundary, next_word_boundary,
    previous_grapheme_boundary, previous_word_boundary, range_from_utf16, range_to_utf16,
};
use crate::{Remote, Voice};

#[derive(Default)]
pub(crate) struct Draft {
    pub text: String,
    selection: FieldSelection,
}

pub(crate) struct Composer {
    pub draft: Draft,
    pub focus: FocusHandle,
    layout: Option<TextLayout>,
    scroll: ScrollHandle,
}

impl Composer {
    pub fn new(cx: &App) -> Self {
        Self {
            draft: Draft::default(),
            focus: cx.focus_handle(),
            layout: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn replace_draft(&mut self, draft: Draft, window: &Window) -> Draft {
        self.layout = None;
        self.scroll.scroll_to_bottom();
        let mut old = std::mem::replace(&mut self.draft, draft);
        window.notify_text_input_changed(&self.focus);
        old.selection.marked = None;
        old
    }

    fn insert_transcript(&mut self, text: &str, window: &Window) {
        let draft = &self.draft;
        let offset = draft.selection.cursor();
        let mut insert = String::new();
        if draft.text[..offset]
            .chars()
            .next_back()
            .is_some_and(|ch| !ch.is_whitespace())
        {
            insert.push(' ');
        }
        insert.push_str(text.trim());
        if draft.text[offset..]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_whitespace())
        {
            insert.push(' ');
        }
        self.replace(offset..offset, &insert, window);
    }

    fn replace(&mut self, range: Range<usize>, text: &str, window: &Window) {
        self.draft.text.replace_range(range.clone(), text);
        self.draft.selection.commit(range.start, text.len());
        self.layout = None;
        if self.draft.selection.cursor() == self.draft.text.len() {
            self.scroll.scroll_to_bottom();
        }
        window.notify_text_input_changed(&self.focus);
    }

    fn position(&self, at: Point<Pixels>) -> Option<usize> {
        let index = self
            .layout
            .as_ref()?
            .index_for_position(at)
            .unwrap_or_else(|i| i);
        Some(index.min(self.draft.text.len()))
    }
}

impl Remote {
    pub(super) fn voice_update(
        &mut self,
        state: &str,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.voice.busy() {
            return;
        }
        if state == "recording" && self.voice == Voice::Permission {
            self.voice = Voice::Recording;
            return;
        }
        self.voice = Voice::Ready;
        self.notice = match state {
            "transcript" => {
                if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
                    self.composer.insert_transcript(&text, window);
                }
                None
            }
            "empty" => Some("No speech recognised."),
            "denied" => Some("Microphone permission denied."),
            "limit" => Some("Recording discarded at the five-minute limit."),
            "capture_failed" => Some("Could not record audio. Check your microphone."),
            "hidden" => Some("Recording cancelled when the tab was hidden."),
            "unconfigured" => Some("Configure dictation on the remote machine."),
            _ => Some("Could not transcribe this recording."),
        };
        self.composer.focus.focus(window, cx);
    }

    pub(super) fn voice_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = match self.voice {
            Voice::Ready | Voice::Unavailable => "Dictate",
            Voice::Permission => "Allow mic…",
            Voice::Recording => "Finish recording",
            Voice::Transcribing => "Transcribing…",
        };
        let button = div()
            .id("dictate")
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0x333333))
            .child(label)
            .when(
                matches!(self.voice, Voice::Ready | Voice::Recording),
                |el| {
                    el.cursor_pointer()
                        .hover(|el| el.bg(rgb(0x414141)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            match this.voice {
                                Voice::Ready if this.command("record", "") => {
                                    this.voice = Voice::Permission
                                }
                                Voice::Recording if this.command("transcribe", "") => {
                                    this.voice = Voice::Transcribing
                                }
                                _ => return,
                            }
                            cx.notify();
                        }))
                },
            );
        div()
            .flex()
            .flex_none()
            .gap_2()
            .items_center()
            .when(self.voice.busy(), |row| {
                row.child(
                    div()
                        .id("cancel-dictation")
                        .px_2()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(0x383838)))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.command("discard", "");
                            this.voice = Voice::Ready;
                            this.composer.focus.focus(window, cx);
                            cx.notify();
                        })),
                )
            })
            .child(button)
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.draft.selection.marked.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let secondary = mods.secondary(cx);
        let draft = &mut self.composer.draft;
        let cursor = draft.selection.cursor();
        let selection = draft.selection.range.clone();
        let by_word = if cx.platform_info().is_mac() {
            mods.alt
        } else {
            mods.control
        };
        let previous = if by_word {
            previous_word_boundary
        } else {
            previous_grapheme_boundary
        };
        let next = if by_word {
            next_word_boundary
        } else {
            next_grapheme_boundary
        };
        match key {
            "enter" if !mods.shift => {
                if !event.is_held {
                    self.submit(window, cx);
                }
            }
            "enter" => self.composer.replace(selection, "\n", window),
            "a" if secondary => draft.selection.select_all(draft.text.len()),
            "left" | "right" | "home" | "end" => {
                let offset = match key {
                    "home" => 0,
                    "end" => draft.text.len(),
                    "left" if !mods.shift && !selection.is_empty() => selection.start,
                    "right" if !mods.shift && !selection.is_empty() => selection.end,
                    "left" => previous(&draft.text, cursor),
                    _ => next(&draft.text, cursor),
                };
                if mods.shift {
                    draft.selection.extend_to(offset);
                } else {
                    draft.selection.collapse_to(offset);
                }
            }
            "backspace" | "delete" => {
                let range = if !selection.is_empty() {
                    selection
                } else if key == "backspace" {
                    previous(&draft.text, cursor)..cursor
                } else {
                    cursor..next(&draft.text, cursor)
                };
                self.composer.replace(range, "", window);
            }
            _ => return,
        }
        window.notify_text_selection_changed(&self.composer.focus);
        cx.stop_propagation();
        cx.notify();
    }

    fn place_caret(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let editor = &mut self.composer;
        editor.focus.focus(window, cx);
        window.request_virtual_keyboard();
        if let Some(offset) = editor.position(event.position) {
            if event.click_count >= 2 {
                editor.draft.selection.range = clicked_word_range(&editor.draft.text, offset);
                editor.draft.selection.reversed = false;
            } else if event.modifiers.shift {
                editor.draft.selection.extend_to(offset);
            } else {
                editor.draft.selection.collapse_to(offset);
            }
            window.notify_text_selection_changed(&editor.focus);
        }
        cx.notify();
    }

    pub fn render_composer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let editor = &mut self.composer;
        let empty = editor.draft.text.is_empty();
        let content = if empty {
            "Message".to_owned()
        } else {
            editor.draft.text.clone()
        };
        let selection = &editor.draft.selection;
        let highlighted = selection.marked.as_ref().unwrap_or(&selection.range);
        let text = StyledText::new(content).with_highlights((!highlighted.is_empty()).then(|| {
            (
                highlighted.clone(),
                HighlightStyle {
                    background_color: Some(rgb(0x3a5376).into()),
                    ..Default::default()
                },
            )
        }));
        let layout = text.layout().clone();
        editor.layout = Some(layout.clone());
        let cursor = selection.cursor();
        let focus = editor.focus.clone();
        let entity = cx.entity();
        div()
            .id("web-composer")
            .flex_1()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0x2a2a2a))
            .border_1()
            .border_color(if focus.is_focused(window) {
                rgb(0x8a8a8a)
            } else {
                rgb(0x3d3d3d)
            })
            .cursor_text()
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::place_caret))
            .child(
                div()
                    .id("web-composer-lines")
                    .relative()
                    .max_h(px(126.))
                    .overflow_y_scroll()
                    .track_scroll(&editor.scroll)
                    .text_color(if empty { rgb(0xa3a3a3) } else { rgb(0xf3f3f3) })
                    .child(text)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                if focus.is_focused(window) {
                                    window.handle_input(
                                        &focus,
                                        ElementInputHandler::new(bounds, entity),
                                        cx,
                                    );
                                    if let Some(origin) = layout.position_for_index(cursor) {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                origin,
                                                size(px(1.5), layout.line_height()),
                                            ),
                                            rgb(0xf3f3f3),
                                        ));
                                    }
                                }
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            )
    }
}

impl EntityInputHandler for Remote {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = &self.composer.draft.text;
        let bytes = range_from_utf16(text, &range);
        *actual = Some(range_to_utf16(text, &bytes));
        Some(text[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let draft = &self.composer.draft;
        Some(UTF16Selection {
            range: range_to_utf16(&draft.text, &draft.selection.range),
            reversed: draft.selection.reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = &mut self.composer.draft;
        draft.selection.range = range_from_utf16(&draft.text, &range);
        draft.selection.reversed = false;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.composer.draft.text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let draft = &self.composer.draft;
        draft
            .selection
            .marked
            .as_ref()
            .map(|range| range_to_utf16(&draft.text, range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composer.draft.selection.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = &self.composer.draft;
        let range = draft
            .selection
            .replacement_range(&draft.text, range.as_ref());
        self.composer.replace(range, text, window);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = &self.composer.draft;
        let range = draft
            .selection
            .replacement_range(&draft.text, range.as_ref());
        let start = range.start;
        self.composer.replace(range, text, window);
        self.composer
            .draft
            .selection
            .mark(start, text, selected.as_ref());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.composer.layout.as_ref()?;
        let bytes = range_from_utf16(&self.composer.draft.text, &range);
        let start = layout
            .position_for_index(bytes.start)
            .unwrap_or(bounds.origin);
        let end = layout.position_for_index(bytes.end).unwrap_or(start);
        Some(Bounds::new(
            start,
            size((end.x - start.x).max(px(1.)), layout.line_height()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.composer
            .position(position)
            .map(|byte| byte_to_utf16(&self.composer.draft.text, byte))
    }

    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> TextInputConfiguration {
        TextInputConfiguration {
            input_action: TextInputAction::Send,
            ..Default::default()
        }
    }
}
