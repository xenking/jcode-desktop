use super::{Item, Panel};
use crate::theme::{Palette, Theme};
use crate::{markdown, text_selection};
use gpui::{prelude::*, *};
use jcode_desktop_model::memory_card::{Action, Body, MemoryCard, relative_time};

pub(super) fn for_item(item: &Item) -> Option<MemoryCard> {
    match item {
        Item::Memory(row) => Some(MemoryCard::injection(row.label(), row.detail())),
        Item::Tool {
            name,
            input,
            output,
            done: true,
            error: None,
            ..
        } if name.trim_start_matches("functions.") == "memory" => MemoryCard::tool(input, output),
        _ => None,
    }
}

fn item_key(index: usize, category: usize, item: usize) -> String {
    format!("memory-item-{index}-{category}-{item}")
}

fn markdown_key(index: usize) -> String {
    format!("memory-markdown-{index}")
}

pub(super) fn selection_segments(
    card: &MemoryCard,
    index: usize,
    expanded: bool,
    screenshot_mode: bool,
) -> Vec<(SharedString, SharedString)> {
    let mut segments = vec![(format!("memory-label-{index}").into(), card.label().into())];
    if !expanded || screenshot_mode {
        return segments;
    }
    match &card.body {
        Body::Categories(groups) => {
            for (category, group) in groups.iter().enumerate() {
                for (item, memory) in group.items.iter().enumerate() {
                    segments.push((
                        item_key(index, category, item).into(),
                        memory.content.clone().into(),
                    ));
                }
            }
        }
        Body::Markdown(source) => segments.extend(markdown::selection_segments_with_prefix(
            source,
            &markdown_key(index),
            false,
            false,
        )),
        Body::Empty => {}
    }
    segments
}

fn chip(theme: &Palette, text: String, accent: Rgba) -> Div {
    div()
        .max_w_full()
        .rounded_full()
        .px_2()
        .bg(theme.INLINE_CODE_BG)
        .text_color(accent)
        .text_size(px(11.))
        .line_height(px(17.))
        .truncate()
        .child(text)
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_memory_card(
        &self,
        index: usize,
        item: &Item,
        card: &MemoryCard,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let expanded = match item {
            Item::Memory(row) => row.state.is_expanded(screenshot_mode),
            Item::Tool { call_id, .. } => self.expanded_regions.contains(call_id),
            _ => false,
        };
        let selector = match (card.action, item) {
            (Action::Recalled(_), Item::Memory(_)) => "memory-divider",
            (Action::Recalled(_), _) => "memory-recall-card",
            (Action::Saved, _) => "memory-save-card",
            (Action::Updated, _) => "memory-update-card",
            (Action::Forgot, _) => "memory-forget-card",
        };
        let accent = match card.action {
            Action::Recalled(_) => theme.LINK,
            _ => theme.WARN,
        };
        let plain = |key: String, text: String| {
            text_selection::plain(self.transcript_selection.clone(), key, text, window, cx)
        };
        let expandable = !matches!(card.body, Body::Empty);
        let counts = if screenshot_mode {
            String::new()
        } else {
            card.category_counts()
        };
        let header = div()
            .relative()
            .children(crate::fixture_control_targets::marker(
                || selector.into(),
                || Some(self.session_id.clone()),
            ))
            .debug_selector(move || selector.into())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_full()
            .bg(theme.HEADER_BG)
            .child(crate::tool_icon::render("memory").flex_none())
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(accent)
                    .child(plain(format!("memory-label-{index}"), card.label())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.TEXT_DIM)
                    .child(counts),
            )
            .when(expandable, |header| {
                header.child(
                    div()
                        .flex_none()
                        .text_color(theme.TEXT_DIM)
                        .child(if expanded { "▾" } else { "▸" }),
                )
            });

        let header = if expandable {
            let tool_id = match item {
                Item::Tool { call_id, .. } => Some(call_id.clone()),
                _ => None,
            };
            crate::keyboard::button(header.id(("memory-card-header", index)))
                .cursor_pointer()
                .on_click(cx.listener(move |panel, _, _, cx| {
                    if let Some(tool_id) = &tool_id {
                        panel.toggle_region(tool_id, cx);
                    } else if let Some(Item::Memory(row)) = panel.items.get_mut(index) {
                        row.toggle(screenshot_mode);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .into_any_element()
        } else {
            header.into_any_element()
        };

        let mut card_view = div()
            .my_1()
            .w_full()
            .max_w(px(720.))
            .min_w_0()
            .text_size(px(13.))
            .line_height(px(19.))
            .child(header);
        if expanded {
            let mut body = div()
                .px_3()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .text_color(theme.TEXT);
            if screenshot_mode {
                body = body.child(
                    div()
                        .text_color(theme.TEXT_DIM)
                        .child("Memory content hidden"),
                );
            } else {
                match &card.body {
                    Body::Categories(groups) => {
                        let now = chrono::Utc::now();
                        for (category, group) in groups.iter().enumerate() {
                            let mut section =
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().flex().child(chip(
                                        theme,
                                        group.title.clone(),
                                        accent,
                                    )));
                            for (item, memory) in group.items.iter().enumerate() {
                                let row = div()
                                    .debug_selector(|| "memory-entry".into())
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().child(plain(
                                        item_key(index, category, item),
                                        memory.content.clone(),
                                    )))
                                    .when_some(memory.updated_at, |row, updated| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "memory-time-{index}-{category}-{item}"
                                                )))
                                                .debug_selector(|| "memory-updated-at".into())
                                                .flex_none()
                                                .text_size(px(11.))
                                                .text_color(theme.TEXT_DIM)
                                                .tooltip(
                                                    crate::components::Tooltip::text(
                                                        updated.to_rfc3339(),
                                                    )
                                                    .builder(),
                                                )
                                                .child(relative_time(updated, now)),
                                        )
                                    });
                                section =
                                    section
                                        .child(row)
                                        .when(!memory.chips.is_empty(), |section| {
                                            section.child(
                                                div().flex().flex_wrap().gap_1().children(
                                                    memory.chips.iter().map(|text| {
                                                        chip(theme, text.clone(), theme.TEXT_DIM)
                                                    }),
                                                ),
                                            )
                                        });
                            }
                            body = body.child(section);
                        }
                    }
                    Body::Markdown(source) => {
                        body = body.child(markdown::render_inline_answer(
                            source,
                            index,
                            &markdown_key(index),
                            &self.transcript_selection,
                            window,
                            cx,
                            self.media_preview_handler(cx),
                        ));
                    }
                    Body::Empty => {}
                }
            }
            card_view = card_view.rounded_xl().bg(theme.TOOL_BG).child(body);
        }
        card_view.into_any_element()
    }
}
