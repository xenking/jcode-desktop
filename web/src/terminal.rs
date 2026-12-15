use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    HighlightStyle, KeyDownEvent, KeyUpEvent, MouseButton, Pixels, Point, Render, StyledText,
    UTF16Selection, Window, canvas, div, prelude::*, px, rgb,
};
use handterm_common::{grid::FLAG_WIDE_CONT, terminal::Terminal, visual::resolve_cell_colors};
use std::ops::Range;
use wasm_bindgen::JsValue;

#[path = "../../crates/jcode-desktop-ui/src/terminal/input_bytes.rs"]
mod keys;

const WIDTH: f32 = 8.4;
const HEIGHT: f32 = 19.;

pub(super) struct Pane {
    engine: Terminal,
    focus: FocusHandle,
    command: js_sys::Function,
    marked: String,
    error: Option<&'static str>,
}

impl Pane {
    pub fn new(command: js_sys::Function, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            engine: Terminal::new_with_scrollback(80, 24, 2000),
            focus,
            command,
            marked: String::new(),
            error: None,
        }
    }

    pub fn output(&mut self, data: &str, cx: &mut Context<Self>) {
        let Ok(bytes) = STANDARD.decode(data) else {
            return;
        };
        self.engine.process(&bytes);
        self.engine.drain_control_strings();
        self.engine.drain_osc();
        self.engine.drain_dcs();
        self.engine.drain_sixel();
        self.engine.drain_apc();
        self.engine.take_osc52_clipboard();
        self.engine.take_title();
        self.engine.take_bell();
        if let Some(response) = self.engine.drain_responses() {
            self.send(&response, cx);
        }
        cx.notify();
    }

    fn send(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        self.engine.grid.scroll_offset = 0;
        let sent = bytes.len() <= 65536
            && self
                .command
                .call2(
                    &JsValue::NULL,
                    &"terminal-input".into(),
                    &STANDARD.encode(bytes).into(),
                )
                .is_ok_and(|value| value.is_truthy());
        self.error = (!sent).then_some("Terminal input not sent. Try a smaller selection.");
        cx.notify();
    }

    fn resize(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let cols = ((bounds.size.width / px(WIDTH)).floor() as u16).clamp(2, 400);
        let rows = ((bounds.size.height / px(HEIGHT)).floor() as u16).clamp(2, 160);
        if (cols, rows) != (self.engine.cols, self.engine.rows) {
            let size = serde_json::json!({"cols":cols, "rows":rows}).to_string();
            if self
                .command
                .call2(&JsValue::NULL, &"terminal-resize".into(), &size.into())
                .is_ok_and(|v| v.is_truthy())
            {
                self.engine.resize(cols, rows);
                cx.notify();
            }
        }
    }

    fn line(&self, row: usize) -> StyledText {
        let grid = &self.engine.grid;
        let mut text = String::new();
        let mut spans: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut last = None;
        for col in 0..grid.cols {
            let cell = grid.cell_at_scroll(row, col);
            if cell.flags & FLAG_WIDE_CONT != 0 {
                continue;
            }
            let cursor = self.engine.cursor_visible
                && grid.scroll_offset == 0
                && grid.cursor_pos() == (col, row);
            let colors = resolve_cell_colors(cell, 0xd6d6d6, 0x131313, cursor, false);
            let start = text.len();
            if let Some(cluster) = grid.cell_grapheme_at_scroll(row, col) {
                text.push_str(cluster);
            } else {
                text.push(cell.char_display());
            }
            let style = (colors.fg, colors.bg);
            if last == Some(style)
                && let Some((range, _)) = spans.last_mut()
            {
                range.end = text.len();
            } else {
                spans.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(rgb(colors.fg).into()),
                        background_color: Some(rgb(colors.bg).into()),
                        ..Default::default()
                    },
                ));
                last = Some(style);
            }
        }
        StyledText::new(text).with_highlights(spans)
    }
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        let view = cx.entity();
        div()
            .id("terminal-grid")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(rgb(0x131313))
            .font_family("Lilex")
            .text_size(px(14.))
            .line_height(px(HEIGHT))
            .whitespace_nowrap()
            .track_focus(&focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    window.request_virtual_keyboard();
                }),
            )
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                let lines = (event.delta.pixel_delta(px(HEIGHT)).y / px(HEIGHT)).round() as isize;
                let grid = &mut this.engine.grid;
                grid.scroll_offset = grid
                    .scroll_offset
                    .saturating_add_signed(lines)
                    .min(grid.scrollback_len());
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.marked.is_empty()
                    && let Some(bytes) =
                        keys::key_bytes(&event.keystroke, &this.engine, false, event.is_held)
                {
                    this.send(&bytes, cx);
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if let Some(bytes) = keys::key_bytes(&event.keystroke, &this.engine, true, false) {
                    this.send(&bytes, cx);
                    cx.stop_propagation();
                }
            }))
            .children(
                (0..self.engine.grid.rows).map(|row| div().h(px(HEIGHT)).child(self.line(row))),
            )
            .when_some(self.error, |el, error| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .text_color(rgb(0xffaaaa))
                        .child(error),
                )
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        if focus.is_focused(window) {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, view.clone()),
                                cx,
                            );
                        }
                        view.update(cx, |pane, cx| pane.resize(bounds, cx));
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }
}

impl EntityInputHandler for Pane {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        Some(self.marked.clone())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked.clear();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.send(text.as_bytes(), cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
    }
    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.send(
                &keys::paste_bytes(&text, self.engine.bracketed_paste_mode()),
                cx,
            );
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
