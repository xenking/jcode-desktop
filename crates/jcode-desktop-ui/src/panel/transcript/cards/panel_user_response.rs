//! Agent-authored responses are transcript content, not tool activity.
use crate::{markdown, text_selection::TextSelection, theme::Theme};
use gpui::{prelude::*, *};

#[derive(Debug, serde::Deserialize, PartialEq)]
pub(super) struct Response {
    pub content: String,
    pub title: Option<String>,
}

pub(super) fn parse(name: &str, input: &str) -> Option<Response> {
    (name == "user_response")
        .then(|| serde_json::from_str(input).ok())
        .flatten()
}

/// The answer a `user_response` call carries, or `None` while it is still a
/// tool row: input not yet complete, or the call failed. The tool result is
/// the same Markdown, so it stands in when restored history lost the input.
pub(super) fn answer(
    name: &str,
    input: &str,
    output: &str,
    done: bool,
    error: Option<&str>,
) -> Option<Response> {
    if name != "user_response" || error.is_some() {
        return None;
    }
    parse(name, input).or_else(|| {
        (done && !output.trim().is_empty()).then(|| Response {
            content: output.to_owned(),
            title: None,
        })
    })
}

pub(super) fn render(
    response: &Response,
    index: usize,
    selection: &Entity<TextSelection>,
    on_preview: markdown::MediaPreviewHandler,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    div()
        .id(("user-response", index))
        .debug_selector(|| "user-response-card".into())
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .rounded_xl()
        .bg(Theme::global().TOOL_BG)
        .p_4()
        .font_family(Theme::global().FONT_AI)
        .text_color(Theme::global().TEXT)
        .when_some(
            response.title.as_ref().filter(|s| !s.trim().is_empty()),
            |el, title| {
                el.child(
                    div()
                        .mb_3()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone()),
                )
            },
        )
        .child(markdown::render_interactive(
            &response.content,
            index,
            selection,
            window,
            cx,
            false,
            on_preview,
        ))
        .into_any_element()
}

pub(super) fn fixture_items_for(fixture: &str) -> Vec<super::Item> {
    let mut items = fixture_items();
    match fixture {
        "user-response-short" => {
            items.truncate(1);
        }
        "user-response-long" => {
            items.remove(0);
        }
        _ => {}
    }
    items
}

pub(super) fn fixture_items() -> Vec<super::Item> {
    let short = "## Ready to review\n\nA short **Markdown response** with a [link](https://example.com), a list, and inline `code`.\n\n- Natural content height\n- No tool chrome";
    let long = (1..=45).map(|i| format!("### Section {i}\n\nThis oversized response remains accessible by scrolling inside the card. **Markdown** stays interactive.\n\n")).collect::<String>();
    [
        ("Short response", short.to_owned()),
        ("Oversized response", long),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (title, content))| super::Item::Tool {
        call_id: format!("user-response-fixture-{i}"),
        name: "user_response".into(),
        input: serde_json::json!({"title": title, "content": content}).to_string(),
        output: String::new(),
        done: true,
        error: None,
        ask: None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[core::prelude::v1::test]
    fn accepts_content_and_optional_title_only_for_response_tool() {
        assert_eq!(
            parse("user_response", r#"{"content":"**hello**"}"#),
            Some(Response {
                content: "**hello**".into(),
                title: None
            })
        );
        assert!(parse("bash", r#"{"content":"hello"}"#).is_none());
        assert!(parse("user_response", r#"{"title":"missing content"}"#).is_none());
        assert!(parse("user_response", r#"{"content":42}"#).is_none());
    }

    #[gpui::test]
    fn an_answer_is_readable_without_expanding_in_full_and_clean_chat(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("response-test", cx);
            workspace
        });
        vcx.run_until_parked();
        let panel = workspace
            .read_with(vcx, |workspace, _| workspace.test_panel(0))
            .unwrap();
        for clean_chat in [false, true] {
            let mut heights = Vec::new();
            for item in fixture_items() {
                panel.update(vcx, |panel, cx| {
                    panel.set_clean_chat(Some(clean_chat), cx);
                    panel.expanded_regions.clear();
                    *panel.items = vec![item];
                    cx.notify();
                });
                vcx.run_until_parked();
                let card = vcx
                    .debug_bounds("user-response-card")
                    .unwrap_or_else(|| panic!("answer must be painted, clean_chat={clean_chat}"));
                let transcript = vcx.debug_bounds("transcript").expect("transcript painted");
                assert!(
                    card.size.width >= transcript.size.width * 0.85,
                    "card should fill transcript: {card:?} {transcript:?}"
                );
                assert!(
                    vcx.debug_bounds("tool-detail-0-scroll").is_none(),
                    "an answer is not a collapsible tool row"
                );
                heights.push(card.size.height);
            }
            assert!(heights[0] > px(0.));
            assert!(
                heights[1] > heights[0] + px(50.),
                "a long answer keeps its full height: {heights:?}"
            );
        }
    }

    #[core::prelude::v1::test]
    fn a_failed_or_unfinished_call_is_not_an_answer() {
        let input = r#"{"content":"hi"}"#;
        assert!(answer("user_response", input, "", false, None).is_some());
        assert!(answer("user_response", input, "", true, Some("no client")).is_none());
        assert!(answer("user_response", "{\"conte", "", false, None).is_none());
        assert_eq!(
            answer("user_response", "{}", "restored **text**", true, None)
                .map(|response| response.content),
            Some("restored **text**".into()),
            "history that lost the input still has the Markdown result"
        );
        assert!(answer("bash", input, "out", true, None).is_none());
    }

    #[core::prelude::v1::test]
    fn fixture_covers_short_and_oversized_markdown() {
        let items = fixture_items();
        let lengths: Vec<_> = items
            .iter()
            .map(|item| match item {
                super::super::Item::Tool { name, input, .. } => {
                    parse(name, input).unwrap().content.len()
                }
                _ => panic!("expected response tool"),
            })
            .collect();
        assert!(lengths[0] < 250);
        assert!(lengths[1] > 5000);
    }
}
