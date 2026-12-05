use super::{Item, Panel, ToolGroup, Transcript, TranscriptRenderRow, TranscriptRowSource};
use crate::tool_icon::{self, Status};
use gpui::{prelude::*, *};
use jcode_sdk::api::CodemodeSummary;
use std::time::Duration;

#[path = "tool_group_fixture.rs"]
mod fixture;
pub(super) use fixture::history as screenshot_history;

#[cfg(test)]
mod tests {
    use super::super::Item;

    #[gpui::test]
    fn the_group_opens_and_closes_with_arrows_and_enter(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("keyboard-tool-group", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![super::screenshot_history().remove(0)], vec![], cx);
        });
        vcx.run_until_parked();
        let header = vcx.debug_bounds("tool-group-header").expect("group header");
        vcx.simulate_click(header.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("operation-group-receipts").is_some());
        for (key, open) in [
            ("left", false),
            ("right", true),
            ("enter", false),
            ("enter", true),
        ] {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            vcx.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.simulate_event(gpui::KeyUpEvent { keystroke });
            vcx.run_until_parked();
            assert_eq!(
                vcx.debug_bounds("operation-group-receipts").is_some(),
                open,
                "{key}"
            );
        }
    }

    #[gpui::test]
    fn consecutive_reads_share_a_transcript_row_without_crossing_assistant_text(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("tool-group", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, _| {
            let read = |id: &str| Item::Tool {
                call_id: id.into(),
                name: "read".into(),
                input: format!(r#"{{"file_path":"{id}.rs"}}"#),
                output: "contents".into(),
                done: true,
                error: None,
                ask: None,
            };
            *panel.items = vec![
                read("one"),
                read("two"),
                Item::Assistant("Checking the other file.".into()),
                read("three"),
            ];
            let rows = panel.transcript_render_rows();
            assert_eq!(
                rows.iter().map(|row| row.index).collect::<Vec<_>>(),
                [0, 2, 3]
            );
        });
    }
}

fn repeat_name(item: &Item) -> Option<&str> {
    let Item::Tool {
        name, ask: None, ..
    } = item
    else {
        return None;
    };
    let name = name.trim_start_matches("functions.");
    (!matches!(
        name,
        "ask" | "memory" | "todo" | "batch" | "codemode" | "exec"
    ))
    .then_some(name)
}

pub(super) fn collect(rows: &mut Vec<TranscriptRenderRow>, items: &Transcript) {
    rows.dedup_by(|next, previous| {
        let TranscriptRowSource::Settled(next) = next.source else {
            return false;
        };
        let (first, end) = match &previous.source {
            TranscriptRowSource::Settled(first) => (*first, first + 1),
            TranscriptRowSource::Group(group) => (group.header(), group.children.end),
            TranscriptRowSource::Owned(_) => return false,
        };
        if next != end
            || repeat_name(&items[first]).is_none_or(|name| repeat_name(&items[next]) != Some(name))
        {
            return false;
        }
        match &mut previous.source {
            TranscriptRowSource::Group(group) => group.children.end += 1,
            _ => {
                previous.source = TranscriptRowSource::Group(Box::new(ToolGroup {
                    children: first..next + 1,
                }))
            }
        }
        true
    });
}

#[derive(Default)]
pub(super) struct Aggregate {
    failed: usize,
    wrapper_failed: bool,
    running: bool,
    pub(super) arguments: Option<usize>,
    pub(super) result: Option<usize>,
    pub(super) elapsed: Option<Duration>,
}

impl Aggregate {
    fn status(&self) -> Status {
        if self.wrapper_failed || self.failed > 0 {
            Status::Failed
        } else if self.running {
            Status::Running
        } else {
            Status::Succeeded
        }
    }
}

impl ToolGroup {
    pub(super) fn label(&self, items: &Transcript) -> String {
        format!(
            "{} ×{}",
            repeat_name(&items[self.header()]).unwrap_or("tool"),
            self.children.len()
        )
    }

    pub(super) fn key(&self, items: &Transcript) -> String {
        let Item::Tool { call_id, .. } = &items[self.header()] else {
            unreachable!("group header is a tool")
        };
        format!("tool-group:{call_id}")
    }
}

pub(super) fn group_label_key(key: &str) -> String {
    format!("tool-group-label:{key}")
}

pub(super) fn is_batch(name: &str) -> bool {
    name.trim_start_matches("functions.") == "batch"
}

pub(super) fn wrapper_label(name: &str, summary: &CodemodeSummary) -> String {
    let count = summary.calls.len().saturating_add(summary.calls_omitted);
    let noun = if count == 1 { "call" } else { "calls" };
    format!("{name} · {count} {noun}")
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_wrapper_tool_group(
        &self,
        index: usize,
        item: &Item,
        summary: &CodemodeSummary,
        display: &crate::config::DisplayConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Item::Tool {
            call_id,
            name,
            input,
            output,
            error,
            ..
        } = item
        else {
            return div().into_any_element();
        };
        let normalized = if super::classify::is_codemode(name) {
            "codemode"
        } else {
            "batch"
        };
        let (args, result) =
            super::labels::tool_row_cost_parts(self.model.as_deref(), name, input, output);
        let aggregate = Aggregate {
            failed: summary
                .calls
                .iter()
                .filter(|call| {
                    matches!(
                        super::codemode_card::receipt_status(call),
                        Status::Failed | Status::Cancelled
                    )
                })
                .count(),
            wrapper_failed: matches!(
                super::codemode_card::tool_status(
                    name,
                    true,
                    error.as_deref(),
                    output,
                    Some(summary)
                ),
                Status::Failed | Status::Cancelled
            ),
            arguments: args,
            result: Some(result),
            elapsed: (summary.calls_omitted == 0).then(|| {
                summary.calls.iter().fold(Duration::ZERO, |total, call| {
                    total.saturating_add(Duration::from_millis(call.duration_ms))
                })
            }),
            ..Aggregate::default()
        };
        let expanded = self.expanded_regions.contains(call_id);
        let header = self.tool_group_header(
            normalized,
            call_id.clone(),
            wrapper_label(normalized, summary),
            &aggregate,
            expanded,
            display.screenshot_mode,
            window,
            cx,
        );
        let mut view = div().w_full().min_w_0().child(header);
        if expanded && !display.screenshot_mode {
            let details = if normalized == "codemode" {
                self.render_codemode_detail(
                    index,
                    call_id,
                    input,
                    output,
                    error.as_deref(),
                    Some(summary),
                    window,
                    cx,
                )
            } else {
                self.render_batch_group_detail(index, call_id, output, summary, window, cx)
            };
            view = view.child(div().pl_3().pt_1().child(details));
        }
        view.into_any_element()
    }

    pub(super) fn render_repeated_tool_group(
        &self,
        group: &ToolGroup,
        display: &crate::config::DisplayConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
        mut render_child: impl FnMut(usize, &mut Window, &mut Context<Self>) -> AnyElement,
    ) -> AnyElement {
        let label = group.label(&self.items);
        let key = group.key(&self.items);
        let expanded = self.expanded_regions.contains(&key);
        let name = repeat_name(&self.items[group.header()]).unwrap_or("tool");
        let mut aggregate = Aggregate {
            arguments: Some(0),
            result: Some(0),
            elapsed: Some(Duration::ZERO),
            ..Aggregate::default()
        };
        for index in group.children.clone() {
            let Item::Tool {
                call_id,
                name,
                input,
                output,
                error,
                done,
                ..
            } = &self.items[index]
            else {
                continue;
            };
            let status =
                super::codemode_card::tool_status(name, *done, error.as_deref(), output, None);
            aggregate.failed += usize::from(matches!(status, Status::Failed | Status::Cancelled));
            aggregate.running |= status == Status::Running;
            let (args, result) =
                super::labels::tool_row_cost_parts(self.model.as_deref(), name, input, output);
            aggregate.arguments = aggregate
                .arguments
                .zip(args)
                .map(|(total, count)| total.saturating_add(count));
            aggregate.result = aggregate.result.map(|total| total.saturating_add(result));
            aggregate.elapsed = aggregate
                .elapsed
                .zip(self.tool_durations.get(call_id).copied())
                .map(|(total, elapsed)| total.saturating_add(elapsed));
        }
        let header = self.tool_group_header(
            name,
            key,
            label,
            &aggregate,
            expanded,
            display.screenshot_mode,
            window,
            cx,
        );
        let mut view = div().w_full().min_w_0().child(header);
        if expanded {
            let mut children = div().pl_3().min_w_0().flex().flex_col();
            for index in group.children.clone() {
                children = children.child(render_child(index, window, cx));
            }
            view = view.child(children);
        }
        view.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn tool_group_header(
        &self,
        name: &str,
        key: String,
        label: String,
        aggregate: &Aggregate,
        expanded: bool,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = crate::theme::Theme::global();
        let status = aggregate.status();
        let wide = window.viewport_size().width >= px(500.);
        let id = SharedString::from(key.clone());
        let selector = format!("operation-group:{key}");
        let focus = self
            .swarm_row_focus
            .borrow_mut()
            .entry(selector.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let click_focus = focus.clone();
        let arrow = key.clone();
        let mut header = crate::keyboard::tracked_button(div().id(id), &focus)
            .debug_selector(|| "tool-group-header".into())
            .relative()
            .children(crate::fixture_control_targets::marker(
                || selector.into(),
                || Some(self.session_id.clone()),
            ))
            .aria_expanded(expanded)
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_full()
            .bg(theme.HEADER_BG)
            .cursor_pointer()
            .on_key_down(cx.listener(move |panel, event: &KeyDownEvent, window, cx| {
                let open = panel.expanded_regions.contains(&arrow);
                match event.keystroke.key.as_str() {
                    "right" if !open => panel.toggle_line(&arrow, cx),
                    "left" if open => panel.toggle_line(&arrow, cx),
                    "left" | "right" => {}
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |panel, _, window, cx| {
                click_focus.focus(window, cx);
                panel.toggle_line(&key, cx);
                cx.stop_propagation();
            }))
            .child(tool_icon::render(name).flex_none())
            .child(
                div()
                    .text_color(if status == Status::Failed {
                        theme.ERROR
                    } else if status == Status::Running {
                        theme.WARN
                    } else {
                        theme.OK
                    })
                    .child(status.glyph()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            );
        if aggregate.failed > 0 {
            header = header.child(
                div()
                    .debug_selector(|| "tool-group-failure".into())
                    .flex_none()
                    .text_color(theme.ERROR)
                    .text_size(px(11.))
                    .child(format!("{} failed", aggregate.failed)),
            );
        }
        if wide && !screenshot_mode {
            let mut parts = Vec::new();
            if let Some(tokens) =
                super::labels::format_tool_cost(aggregate.arguments, aggregate.result)
            {
                parts.push(tokens);
            }
            if let Some(elapsed) = aggregate.elapsed {
                parts.push(super::format_tool_elapsed(elapsed));
            }
            header = header.child(
                div()
                    .id("tool-group-stats")
                    .debug_selector(|| "tool-group-stats".into())
                    .tooltip(crate::components::Tooltip::text(if super::classify::is_codemode(name) || is_batch(name) {
                        "Wrapper arguments / result tokens. Duration sums the recorded child calls."
                    } else {
                        "Total arguments / result tokens and duration for the grouped calls."
                    }).builder())
                    .flex_none()
                    .text_color(theme.TEXT_FAINT)
                    .text_size(px(11.))
                    .child(parts.join(" · ")),
            );
        }
        header
            .child(
                div()
                    .flex_none()
                    .text_color(theme.TEXT_DIM)
                    .child(if expanded { "▾" } else { "▸" }),
            )
            .into_any_element()
    }
}
