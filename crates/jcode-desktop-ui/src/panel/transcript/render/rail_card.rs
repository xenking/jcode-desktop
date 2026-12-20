//! Compact preview for one transcript marker.
use super::*;
use crate::components::{Button, ButtonStyle, KeybindingBadge, styles::TextSize};
use crate::message_rail::relative_age;
use std::collections::HashMap;
/// Everything the hover card says about one turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TurnPreview {
    pub(super) prompt: String,
    /// What the turn did: the lead of its final reply, else its latest tool
    /// intent while it is still working.
    pub(super) summary: Option<String>,
    /// Lines added and removed by the turn's file edits.
    pub(super) diff: Option<(usize, usize)>,
    pub(super) tool_calls: usize,
    /// Image attachments referenced by the prompt, shown as a count.
    pub(super) images: usize,
    pub(super) timestamp_ms: Option<i64>,
}

/// Build the card contents for the turn starting at `turn_item`, ending
/// before `next_item`. `live_text` is the streaming reply of the latest turn.
pub(super) fn turn_preview(
    items: &[Item],
    turn_item: usize,
    next_item: usize,
    user_times: &HashMap<usize, i64>,
    live_text: Option<&str>,
) -> TurnPreview {
    let (prompt, images) = match items.get(turn_item) {
        Some(Item::User(prompt)) => {
            let (text, images) = strip_image_markers(&super::voice::tag::strip(prompt.as_str()).0);
            (text.trim().to_owned(), images)
        }
        Some(Item::Tool {
            name, output, ask, ..
        }) => {
            let text = crate::panel::ask::resolve_record(name, ask.as_deref(), output)
                .map(|record| record.preview_text())
                .unwrap_or_else(|| "Decision unavailable".into());
            strip_image_markers(&text)
        }
        _ => (String::new(), 0),
    };
    let slice = items
        .get(turn_item + 1..next_item.min(items.len()))
        .unwrap_or_default();
    let mut reply = None;
    let mut intent = None;
    let mut tool_calls = 0;
    let mut diff: Option<(usize, usize)> = None;
    let mut stats_time = None;
    for item in slice {
        match item {
            Item::Tool {
                name,
                input,
                output,
                done,
                error,
                ..
            } => {
                tool_calls += 1;
                let summary = tool_row_summary(name, input);
                if !summary.trim().is_empty() {
                    intent = Some(summary);
                }
                if *done
                    && error.is_none()
                    && let Some(preview) = crate::diff_model::from_tool_result(name, input, output)
                {
                    let (added, removed) = preview.counts();
                    let total = diff.get_or_insert((0, 0));
                    total.0 += added;
                    total.1 += removed;
                }
            }
            Item::ResponseStats(stats) => {
                stats_time = stats_time.or(stats.at_ms);
            }
            _ => {
                if let Some(text) = item.assistant_text()
                    && !text.trim().is_empty()
                {
                    reply = Some(text);
                }
            }
        }
    }
    TurnPreview {
        prompt,
        summary: reply
            .or(live_text)
            .filter(|text| !text.trim().is_empty())
            .or(intent.as_deref())
            .map(|text| text.trim().to_owned()),
        diff: diff.filter(|&(added, removed)| added + removed > 0),
        tool_calls,
        images,
        timestamp_ms: user_times.get(&turn_item).copied().or(stats_time),
    }
}

/// `text` without its `[#img_…]` / `[#image N]` markers, and how many it had.
/// The space around a removed marker collapses to one.
pub(super) fn strip_image_markers(text: &str) -> (String, usize) {
    let ranges = crate::image_chip::image_marker_ranges(text);
    if ranges.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for range in &ranges {
        out.push_str(&text[from..range.start]);
        from = range.end;
        out.truncate(out.trim_end_matches([' ', '\t']).len());
        let rest = &text[from..];
        let skipped = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        from += skipped;
        if !out.is_empty() && !out.ends_with('\n') && !text[from..].starts_with('\n') {
            out.push(' ');
        }
    }
    out.push_str(&text[from..]);
    (out.trim_end().to_owned(), ranges.len())
}

/// The card for a turn before the loaded window; clicking pages it in.
pub(super) fn unloaded_preview(turn: usize, total: usize) -> TurnPreview {
    TurnPreview {
        prompt: format!(
            "Message {} of {total} is in older history. Click to load it.",
            turn + 1
        ),
        ..TurnPreview::default()
    }
}

fn bookmark_hint_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌘"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl"
    }
}

fn step_hint_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌥"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Alt"
    }
}

pub(super) const REQUEST_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/account.svg");
const CLOCK_ICON: &[u8] = include_bytes!("../../../../../../assets/icons/history.svg");

/// Keep normal messages intact. Long messages disclose their original text on demand.
pub(super) fn preview_text(
    text: &str,
    expanded: bool,
    chars: usize,
    lines: usize,
) -> (String, bool) {
    let char_end = text.char_indices().nth(chars).map(|(index, ch)| {
        if ch.is_whitespace() {
            return index;
        }
        // Avoid cutting a word in half. Keep a hard bound for very long tokens.
        text[..index]
            .rfind(char::is_whitespace)
            .filter(|&boundary| boundary > index / 2)
            .unwrap_or(index)
    });
    let line_end = text
        .match_indices('\n')
        .nth(lines - 1)
        .map(|(index, _)| index);
    let end = char_end.into_iter().chain(line_end).min();
    match (end, expanded) {
        (Some(end), false) => (format!("{}…", text[..end].trim_end()), true),
        (Some(_), true) => (text.to_owned(), true),
        (None, _) => (text.to_owned(), false),
    }
}

fn turn_time(ms: i64) -> Option<String> {
    let local = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(&chrono::Local);
    let exact = local.format("%b %-d, %Y at %-I:%M %p");
    let now = response_stats::now_ms();
    let age = relative_age(ms, now).or_else(|| {
        let weeks = now?.saturating_sub(ms) / (7 * 86_400_000);
        match weeks {
            1 => Some("1 week ago".into()),
            2..=52 => Some(format!("{weeks} weeks ago")),
            _ => None,
        }
    });
    Some(match age {
        Some(age) => format!("{age} ({exact})"),
        None => exact.to_string(),
    })
}

pub(super) fn disclosure(id: &'static str, label: &'static str) -> Button {
    Button::new(id, label)
        .debug_selector(id)
        .button_style(ButtonStyle::Subtle)
        .text_size(TextSize::XSmall)
        .w_full()
        .h(px(21.0))
        .flex_none()
}

fn stats(preview: &TurnPreview) -> Option<gpui::Div> {
    let theme = Theme::global();
    let images = (preview.images > 0).then(|| match preview.images {
        1 => "1 image".to_owned(),
        n => format!("{n} images"),
    });
    if preview.diff.is_some() || preview.tool_calls > 0 || images.is_some() {
        return Some(
            div()
                .debug_selector(|| "user-message-rail-card-stats".into())
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(TextSize::XSmall.px())
                .line_height(px(14.0))
                .whitespace_nowrap()
                .children(preview.diff.map(|(added, removed)| {
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(4.0))
                        .font_family(theme.mono_family())
                        .child(div().text_color(theme.OK).child(format!("+{added}")))
                        .child(div().text_color(theme.ERROR).child(format!("−{removed}")))
                }))
                .when(preview.diff.is_some() && preview.tool_calls > 0, |el| {
                    el.child(div().flex_none().text_color(theme.TEXT_FAINT).child("·"))
                })
                .when(preview.tool_calls > 0, |el| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.TEXT_FAINT)
                            .child(if preview.tool_calls == 1 {
                                "1 tool call".to_owned()
                            } else {
                                format!("{} tool calls", preview.tool_calls)
                            }),
                    )
                })
                .when_some(images, |el, images| {
                    el.when(preview.diff.is_some() || preview.tool_calls > 0, |el| {
                        el.child(div().flex_none().text_color(theme.TEXT_FAINT).child("·"))
                    })
                    .child(
                        div()
                            .debug_selector(|| "user-message-rail-card-images".into())
                            .flex_none()
                            .text_color(theme.TEXT_FAINT)
                            .child(images),
                    )
                }),
        );
    }

    None
}

pub(super) fn footer(preview: &TurnPreview, bookmarked: bool) -> gpui::Div {
    let theme = Theme::global();
    let time = preview.timestamp_ms.and_then(turn_time);
    let mut card = div()
        .w_full()
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(7.))
        .children(stats(preview));
    if let Some(time) = time {
        card = card.child(
            div()
                .debug_selector(|| "user-message-rail-card-time".into())
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_none()
                .child(
                    gpui::svg()
                        .data(CLOCK_ICON)
                        .text_color(theme.TEXT_DIM)
                        .size(px(12.))
                        .flex_none(),
                )
                .child(div().flex_1().min_w_0().child(time)),
        );
    }

    card.child(hints(bookmarked))
}

fn hints(bookmarked: bool) -> gpui::Div {
    let theme = Theme::global();
    let hint = |selector: &'static str, keys: &'static str, label: &'static str| {
        div()
            .debug_selector(move || selector.into())
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(KeybindingBadge::new(keys))
            .child(div().min_w_0().truncate().child(label))
    };
    div()
        .debug_selector(|| "user-message-rail-card-hints".into())
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .justify_between()
        .gap(px(4.0))
        .text_size(px(11.0))
        .line_height(px(16.0))
        .text_color(theme.TEXT_FAINT)
        .child(hint(
            "user-message-rail-card-hint-bookmark",
            bookmark_hint_key(),
            if bookmarked {
                "click to remove bookmark"
            } else {
                "click to bookmark"
            },
        ))
        .child(hint(
            "user-message-rail-card-hint-step",
            step_hint_key(),
            "scroll by markers",
        ))
}

#[test]
fn preview_keeps_words_whole_and_can_expand_the_full_message() {
    let text = "Show all 📎 attachments";
    assert_eq!(
        preview_text(text, false, 12, 3),
        ("Show all 📎…".to_owned(), true)
    );
    assert_eq!(preview_text(text, true, 12, 3), (text.to_owned(), true));
    assert_eq!(
        preview_text("abcdefgh", false, 5, 3),
        ("abcde…".to_owned(), true)
    );
}
