//! `memory` tool calls render as their own labelled rows, as the TUI does.
//!
//! A read and a write are different events with different wording: a recall is
//! `recalled N memories` followed by the entries it returned, and a save is
//! `saved (category)` followed by the note. The generic tool row showed both as
//! one collapsed line (`recall 'mold'`, `remember: …`), which hid what was read
//! or written and made the two look alike. Only `recall` and `remember` get a
//! row here; `search`, `list`, `forget`, `tag`, `link` and `related` keep the
//! generic row, exactly as the TUI leaves them.
//!
//! The entries are parsed from the tool's own output (`- [category] content`
//! lines), so a restored session renders the same row from stored history as
//! the live one did from the stream.
use super::Item;
use crate::text_selection::{self, TextSelection};
use crate::theme::{Palette, Theme};
use gpui::{prelude::*, *};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    category: String,
    content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Recalled(Vec<Entry>),
    Saved { category: String, note: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct View<'a> {
    kind: Kind,
    /// The tool's raw output, shown one click away. It carries the memory ids
    /// and relevance scores the TUI drops from its tiles.
    raw: &'a str,
}

impl View<'_> {
    /// The TUI header wording, without its emoji: the badge already carries
    /// the memory glyph and name.
    fn label(&self) -> String {
        match &self.kind {
            Kind::Recalled(entries) => {
                let count = entries.len();
                format!(
                    "recalled {count} memor{}",
                    if count == 1 { "y" } else { "ies" }
                )
            }
            Kind::Saved { category, .. } => format!("saved ({category})"),
        }
    }

    pub(super) fn selection_segments(&self, index: usize, expanded: bool) -> Vec<(String, String)> {
        let mut segments = vec![(format!("memory-label-{index}"), self.label())];
        match &self.kind {
            Kind::Recalled(entries) => {
                for (n, entry) in entries.iter().enumerate() {
                    segments.push((entry_key(index, n, "category"), entry.category.clone()));
                    if !entry.content.is_empty() {
                        segments.push((entry_key(index, n, "content"), entry.content.clone()));
                    }
                }
            }
            Kind::Saved { note, .. } if !note.is_empty() => {
                segments.push((format!("memory-note-{index}"), note.clone()));
            }
            Kind::Saved { .. } => {}
        }
        if expanded && !self.raw.is_empty() {
            segments.push((format!("memory-raw-{index}"), self.raw.to_owned()));
        }
        segments
    }

    fn selector(&self) -> &'static str {
        match self.kind {
            Kind::Recalled(_) => "memory-recall-card",
            Kind::Saved { .. } => "memory-save-card",
        }
    }

    /// Recall reads cool, save reads warm, the distinction the TUI paints.
    fn accent(&self, theme: &Palette) -> Rgba {
        match self.kind {
            Kind::Recalled(_) => theme.LINK,
            Kind::Saved { .. } => theme.WARN,
        }
    }
}

fn entry_key(index: usize, entry: usize, part: &str) -> String {
    format!("memory-entry-{index}-{entry}-{part}")
}

/// A finished, successful `memory` call that has something to show.
pub(super) fn visible(item: &Item, screenshot_mode: bool) -> Option<View<'_>> {
    let Item::Tool {
        name,
        input,
        output,
        done: true,
        error: None,
        ..
    } = item
    else {
        return None;
    };
    if screenshot_mode || name.trim_start_matches("functions.") != "memory" {
        return None;
    }
    let input: serde_json::Value = serde_json::from_str(input).ok()?;
    match input.get("action")?.as_str()? {
        "recall" => {
            let entries = recall_entries(output);
            // The TUI falls through to a plain tool row when a recall returns
            // no entries, for example when nothing matched.
            if entries.is_empty() {
                return None;
            }
            Some(View {
                kind: Kind::Recalled(entries),
                raw: output.trim(),
            })
        }
        "remember"
            if output.trim_start().starts_with("Remembered ")
                || matches!(output.trim(), "Remembered." | "Saved memory") =>
        {
            let note = input
                .get("content")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let category = input
                .get("category")
                .and_then(|value| value.as_str())
                .or_else(|| input.get("tag").and_then(|value| value.as_str()))
                .unwrap_or("fact")
                .to_owned();
            Some(View {
                kind: Kind::Saved { category, note },
                raw: output.trim(),
            })
        }
        _ => None,
    }
}

/// The same `- [category] content` parse the TUI applies to a recall result.
fn recall_entries(output: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("- [") else {
            continue;
        };
        let Some(end) = rest.find(']') else {
            continue;
        };
        let category = rest[..end].to_owned();
        let mut content = rest[end + 1..].trim();
        if let Some(tag_start) = content.rfind(" [") {
            content = content[..tag_start].trim();
        }
        entries.push(Entry {
            category,
            content: content.to_owned(),
        });
    }
    entries
}

fn category_chip(theme: &Palette, category: impl IntoElement, accent: Rgba) -> Div {
    div()
        .flex_none()
        .pt(px(2.0))
        .font_family(theme.FONT_MONO)
        .text_size(px(10.5))
        .line_height(px(14.0))
        .text_color(accent)
        .child(category)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    index: usize,
    view: &View<'_>,
    tokens: Option<Div>,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    selection: &Entity<TextSelection>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = Theme::global();
    let accent = view.accent(theme);
    let plain =
        |key: String, text: String| text_selection::plain(selection.clone(), key, text, window, cx);
    let on_toggle = std::rc::Rc::new(on_toggle);
    let selector = view.selector();

    let header_toggle = on_toggle.clone();
    let header = div()
        .id(("memory-card-header", index))
        .debug_selector(|| "memory-card-header".into())
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .bg(theme.HEADER_BG)
        .cursor_pointer()
        .on_click(move |event, window, cx| header_toggle(event, window, cx))
        .child(crate::tool_icon::render_badge("memory", true, false))
        .child(
            div()
                .debug_selector(|| "memory-card-label".into())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent)
                .child(plain(format!("memory-label-{index}"), view.label())),
        )
        .when_some(tokens, |el, tokens| el.child(tokens))
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(theme.TEXT_FAINT)
                .child(if expanded { "▾" } else { "▸" }),
        );

    let body =
        match &view.kind {
            Kind::Recalled(entries) => div().flex().flex_col().gap_1().px_3().py_2().children(
                entries.iter().enumerate().map(|(n, entry)| {
                    div()
                        .debug_selector(|| "memory-entry".into())
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .px_2()
                        .py(px(3.0))
                        .rounded_full()
                        .bg(theme.INLINE_CODE_BG)
                        .child(category_chip(
                            theme,
                            plain(entry_key(index, n, "category"), entry.category.clone()),
                            accent,
                        ))
                        .when(!entry.content.is_empty(), |row| {
                            row.child(div().flex_1().min_w_0().text_color(theme.TEXT).child(plain(
                                entry_key(index, n, "content"),
                                entry.content.clone(),
                            )))
                        })
                }),
            ),
            Kind::Saved { note, .. } if !note.is_empty() => div()
                .px_3()
                .py_2()
                .text_color(theme.TEXT)
                .child(plain(format!("memory-note-{index}"), note.clone())),
            Kind::Saved { .. } => div(),
        };

    let raw = (expanded && !view.raw.is_empty()).then(|| {
        div()
            .debug_selector(|| "memory-raw-output".into())
            .mx_3()
            .mb_2()
            .p_2()
            .rounded_lg()
            .bg(theme.CODE_BG)
            .font_family(theme.FONT_MONO)
            .text_size(px(11.0))
            .line_height(relative(1.45))
            .text_color(theme.CODE_TEXT)
            .child(plain(format!("memory-raw-{index}"), view.raw.to_owned()))
    });

    div()
        .id(("memory-card", index))
        .debug_selector(move || selector.into())
        .flex_none()
        .flex()
        .flex_col()
        .max_w(px(720.0))
        .my_1()
        .rounded_xl()
        .border_1()
        .border_color(theme.TOOL_BORDER)
        .bg(theme.TOOL_BG)
        .overflow_hidden()
        .text_size(px(13.0))
        .line_height(px(20.0))
        .child(header)
        .child(body)
        .when_some(raw, |el, raw| el.child(raw))
        .into_any_element()
}
