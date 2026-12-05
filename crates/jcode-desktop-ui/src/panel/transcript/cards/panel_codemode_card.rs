use super::classify::wrapper_failed;
use super::*;
use jcode_sdk::api::{CodemodeCall, CodemodeCallStatus, CodemodeSummary};

pub(super) fn history_summaries(
    messages: &[jcode_sdk::HistoryMessage],
) -> impl Iterator<Item = (String, Box<CodemodeSummary>)> + '_ {
    messages.iter().filter_map(|message| {
        let tool = message.tool.as_ref()?;
        if message.role != "tool" || !captures_receipts(&tool.name) {
            return None;
        }
        Some((tool.id.clone(), tool.codemode.as_ref()?.clone()))
    })
}

pub(super) fn captures_receipts(name: &str) -> bool {
    classify::is_codemode(name) || name.trim_start_matches("functions.") == "batch"
}

pub(super) fn codemode_grouped(summary: &CodemodeSummary) -> bool {
    summary.calls.len().saturating_add(summary.calls_omitted) > 1
}

type ReceiptSummary = fn(&CodemodeCall) -> String;

const NATIVE_RECEIPTS: &[(&str, ReceiptSummary)] = &[
    ("swarm", |call| {
        swarm_card::from_codemode(call, "").receipt_label()
    }),
    ("todo", generic_receipt_summary),
    ("bash", generic_receipt_summary),
    ("read", generic_receipt_summary),
    ("edit", generic_receipt_summary),
    ("agentgrep", generic_receipt_summary),
    ("bg", generic_receipt_summary),
];

pub(super) fn tool_name(call: &CodemodeCall) -> &str {
    call.tool.trim_start_matches("functions.")
}

fn recognised(call: &CodemodeCall) -> bool {
    let name = tool_name(call);
    receipt_renderer(name).is_some() && (name != "swarm" || call.action.is_some())
}

fn receipt_renderer(name: &str) -> Option<ReceiptSummary> {
    NATIVE_RECEIPTS
        .iter()
        .find_map(|&(tool, render)| (tool == name).then_some(render))
}

pub(super) fn primary_call(summary: &CodemodeSummary) -> Option<&CodemodeCall> {
    if summary.calls_omitted != 0 {
        return None;
    }
    let mut meaningful = summary
        .calls
        .iter()
        .filter(|call| recognised(call) && tool_name(call) != "todo");
    let primary = meaningful.next()?;
    (meaningful.next().is_none() && primary.status != CodemodeCallStatus::Interrupted)
        .then_some(primary)
}

pub(super) fn single_swarm(summary: &CodemodeSummary) -> Option<&CodemodeCall> {
    primary_call(summary).filter(|call| classify::is_swarm(&call.tool))
}

pub(super) fn receipt_status(call: &CodemodeCall) -> crate::tool_icon::Status {
    use crate::tool_icon::Status;
    match call.status {
        CodemodeCallStatus::Success => Status::Succeeded,
        CodemodeCallStatus::Error => Status::Failed,
        CodemodeCallStatus::Interrupted => Status::Cancelled,
    }
}

pub(super) fn tool_status(
    name: &str,
    done: bool,
    error: Option<&str>,
    output: &str,
    summary: Option<&CodemodeSummary>,
) -> crate::tool_icon::Status {
    tool_row_status(
        name,
        done,
        error,
        output,
        summary,
        summary.and_then(primary_call).map(receipt_status),
    )
}

pub(super) fn receipt_summary(call: &CodemodeCall) -> String {
    receipt_renderer(tool_name(call)).unwrap_or(generic_receipt_summary)(call)
}

fn generic_receipt_summary(call: &CodemodeCall) -> String {
    if let Some(preview) = &call.preview {
        return tool_row_summary(
            tool_name(call),
            &serde_json::json!({"intent": preview}).to_string(),
        );
    }
    call.action.clone().unwrap_or_default()
}

fn rollup_labels(summary: &CodemodeSummary) -> Option<(Vec<String>, usize)> {
    if primary_call(summary).is_some() || !summary.calls.iter().any(recognised) {
        return None;
    }
    const MAX_CHIPS: usize = 3;
    let visible = summary
        .calls
        .iter()
        .filter(|call| recognised(call))
        .take(MAX_CHIPS);
    let labels: Vec<_> = visible
        .map(|call| {
            let detail = if classify::is_swarm(&call.tool) {
                swarm_card::from_codemode(call, "").receipt_peer()
            } else {
                call.action.clone().unwrap_or_default()
            };
            if detail.is_empty() {
                tool_name(call).to_owned()
            } else if tool_name(call) == "swarm" && detail == "await_members" {
                "swarm await".to_owned()
            } else {
                format!("{} {detail}", tool_name(call))
            }
        })
        .collect();
    let hidden = summary
        .calls
        .len()
        .saturating_add(summary.calls_omitted)
        .saturating_sub(labels.len());
    Some((labels, hidden))
}

pub(super) fn rollup_text(summary: &CodemodeSummary) -> Option<String> {
    let (mut labels, hidden) = rollup_labels(summary)?;
    if hidden > 0 {
        labels.push(format!("+{hidden}"));
    }
    Some(labels.join(" · "))
}

pub(super) fn render_rollup(summary: &CodemodeSummary) -> Option<gpui::Div> {
    let (labels, hidden) = rollup_labels(summary)?;
    let theme = Theme::global();
    Some(
        div()
            .debug_selector(|| "codemode-rollup".into())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(11.))
            .text_color(theme.TEXT_DIM)
            .children(labels.into_iter().map(|label| {
                div()
                    .min_w_0()
                    .truncate()
                    .px_2()
                    .rounded_full()
                    .bg(theme.INLINE_CODE_BG)
                    .child(label)
            }))
            .children((hidden > 0).then(|| div().flex_none().child(format!("+{hidden}")))),
    )
}

fn source(input: &str) -> Option<String> {
    let args: serde_json::Value = serde_json::from_str(input).ok()?;
    ["code", "script", "source", "js"]
        .into_iter()
        .find_map(|key| args.get(key)?.as_str().map(str::to_owned))
}

fn separate_error<'a>(body: &str, error: Option<&'a str>) -> Option<&'a str> {
    let body_diagnostic = body.strip_prefix("error: ").unwrap_or(body).trim();
    error.filter(|error| error.trim() != body_diagnostic)
}

fn receipt_detail(call: &CodemodeCall) -> String {
    let mut parts = [call.diagnostic.as_deref(), call.preview.as_deref()]
        .into_iter()
        .flatten()
        .map(strip_ansi)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        parts.push("No additional details were recorded for this call.".to_owned());
    }
    parts.join("\n")
}

fn report_body(output: &str, body_bytes: Option<usize>) -> &str {
    body_bytes
        .and_then(|end| output.get(..end))
        .unwrap_or(output)
}

fn display_result(report: &str) -> &str {
    match report.strip_prefix("result:\n") {
        Some(result) if result.trim_end_matches('\n').is_empty() => "\"\"",
        Some(result) => result,
        None => report,
    }
}

fn compact_details(summary: Option<&CodemodeSummary>) -> bool {
    summary.is_some_and(|summary| summary.calls.iter().any(recognised))
}

pub(super) fn detail_segments(
    index: usize,
    call_id: &str,
    input: &str,
    output: &str,
    error: Option<&str>,
    summary: Option<&CodemodeSummary>,
    regions: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let report = report_body(
        output,
        summary.and_then(|summary| summary.report_body_bytes),
    );
    if let Some(error) = separate_error(report, error) {
        rows.push((format!("codemode-error-{index}"), strip_ansi(error)));
    }
    if let Some(summary) = summary
        && (codemode_grouped(summary) || regions.contains(&format!("codemode-calls:{call_id}")))
    {
        rows.extend(receipt_segments(index, call_id, summary, regions));
    }
    if !compact_details(summary) || regions.contains(&format!("codemode-result:{call_id}")) {
        rows.push((
            format!("codemode-result-{index}"),
            strip_ansi(display_result(report)),
        ));
    }
    if !compact_details(summary) || regions.contains(&format!("codemode-source:{call_id}")) {
        if let Some(source) = source(input) {
            rows.push((format!("codemode-source-{index}"), source));
        } else {
            rows.push((
                format!("tool-detail-{index}"),
                tool_output::ToolDetail::arguments(input).into_text(),
            ));
        }
    }
    rows
}

fn receipt_segments(
    index: usize,
    call_id: &str,
    summary: &CodemodeSummary,
    regions: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for (ordinal, call) in summary.calls.iter().enumerate() {
        let title = format!(
            "{} {} {}",
            receipt_status(call).glyph(),
            tool_name(call),
            receipt_summary(call)
        );
        rows.push((
            format!("codemode-call-title-{index}-{ordinal}"),
            title.trim_end().to_owned(),
        ));
        if regions.contains(&format!("codemode-call:{call_id}:{ordinal}")) {
            rows.push((
                format!("codemode-call-detail-{index}-{ordinal}"),
                receipt_detail(call),
            ));
        }
    }
    rows
}

pub(super) fn batch_detail_segments(
    index: usize,
    call_id: &str,
    output: &str,
    summary: &CodemodeSummary,
    regions: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut rows = receipt_segments(index, call_id, summary, regions);
    if regions.contains(&format!("codemode-result:{call_id}")) {
        rows.push((format!("codemode-result-{index}"), strip_ansi(output)));
    }
    rows
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_codemode_detail(
        &self,
        index: usize,
        call_id: &str,
        input: &str,
        output: &str,
        error: Option<&str>,
        summary: Option<&CodemodeSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let failed = wrapper_failed(summary, error, output);
        let report = report_body(
            output,
            summary.and_then(|summary| summary.report_body_bytes),
        );
        let body = display_result(report);
        let error = separate_error(report, error);
        let stored =
            body.starts_with("Result stored (") || body.starts_with("console:\nResult stored (");
        let heading = if failed && error.is_none() {
            "Codemode error"
        } else if stored {
            "Stored result"
        } else {
            "Result"
        };
        let compact = compact_details(summary);
        let result = (!body.is_empty()).then(|| {
            self.render_codemode_section(call_id, "result", heading, compact, cx, |this, cx| {
                this.codemode_section(
                    if failed && error.is_none() {
                        "codemode-error"
                    } else if stored {
                        "codemode-stored-result"
                    } else {
                        "codemode-result"
                    },
                    format!("codemode-result-{index}"),
                    heading,
                    body,
                    window,
                    cx,
                )
                .when(failed && error.is_none(), |el| el.text_color(theme.ERROR))
                .into_any_element()
            })
        });
        let source = if source(input).is_some() {
            Some(self.render_codemode_section(
                call_id,
                "source",
                "Source",
                compact,
                cx,
                |this, cx| {
                    this.render_codemode_source(index, input, window, cx)
                        .expect("source is present")
                },
            ))
        } else {
            let args = tool_output::ToolDetail::arguments(input);
            (!args.is_empty()).then(|| {
                tool_output::selectable_arguments(
                    args,
                    index,
                    self.transcript_selection.clone(),
                    window,
                    cx,
                )
                .into_any_element()
            })
        };
        div()
            .debug_selector(|| "codemode-detail".into())
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(error, |el, error| {
                el.child(
                    self.codemode_section(
                        "codemode-error",
                        format!("codemode-error-{index}"),
                        "Codemode error",
                        error,
                        window,
                        cx,
                    )
                    .text_color(theme.ERROR),
                )
            })
            .children(summary.map(|summary| {
                if codemode_grouped(summary) {
                    self.render_group_receipts(index, call_id, summary, window, cx)
                        .into_any_element()
                } else {
                    self.render_codemode_calls(index, call_id, summary, window, cx)
                }
            }))
            .children(result)
            .children(source)
            .into_any_element()
    }

    fn render_codemode_section(
        &self,
        call_id: &str,
        section: &'static str,
        heading: &'static str,
        compact: bool,
        cx: &mut Context<Self>,
        body: impl FnOnce(&Self, &mut Context<Self>) -> gpui::AnyElement,
    ) -> gpui::AnyElement {
        if !compact {
            return body(self, cx);
        }
        let key = format!("codemode-{section}:{call_id}");
        let expanded = self.expanded_regions.contains(&key);
        let selector = format!("codemode-{section}-toggle");
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .child(self.codemode_disclosure(key, selector, heading.to_owned(), expanded, cx))
            .children(expanded.then(|| body(self, cx)))
            .into_any_element()
    }

    fn codemode_disclosure(
        &self,
        key: String,
        selector: String,
        label: String,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::global();
        crate::keyboard::button(div().id(key.clone()))
            .debug_selector(move || selector.clone())
            .aria_expanded(expanded)
            .cursor_pointer()
            .self_start()
            .rounded_full()
            .px_2()
            .py(px(1.))
            .text_size(px(11.))
            .text_color(theme.TEXT_DIM)
            .hover(|el| el.bg(theme.TOOL_BORDER))
            .child(format!("{} {label}", if expanded { "▾" } else { "▸" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_line(&key, cx);
            }))
    }

    pub(super) fn render_batch_group_detail(
        &self,
        index: usize,
        call_id: &str,
        output: &str,
        summary: &CodemodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let receipts = self.render_group_receipts(index, call_id, summary, window, cx);
        let result =
            self.render_codemode_section(call_id, "result", "Result", true, cx, |panel, cx| {
                panel
                    .codemode_section(
                        "batch-result",
                        format!("codemode-result-{index}"),
                        "Result",
                        output,
                        window,
                        cx,
                    )
                    .into_any_element()
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(receipts)
            .child(result)
            .into_any_element()
    }

    pub(super) fn render_group_receipts(
        &self,
        index: usize,
        call_id: &str,
        summary: &CodemodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .debug_selector(|| "operation-group-receipts".into())
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .children(summary.calls.iter().enumerate().map(|(ordinal, call)| {
                self.render_codemode_call(index, call_id, ordinal, call, window, cx)
            }))
            .when(summary.calls_omitted != 0, |el| {
                el.child(
                    div()
                        .text_color(Theme::global().TEXT_DIM)
                        .child(format!("{} more calls not recorded", summary.calls_omitted,)),
                )
            })
    }

    fn render_codemode_calls(
        &self,
        index: usize,
        call_id: &str,
        summary: &CodemodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let count = summary.calls.len().saturating_add(summary.calls_omitted);
        if count == 0 {
            return div()
                .debug_selector(|| "codemode-no-calls".into())
                .text_color(theme.TEXT_FAINT)
                .child("No tools were called")
                .into_any_element();
        }
        let failures = summary
            .calls
            .iter()
            .filter(|call| call.status != CodemodeCallStatus::Success)
            .count();
        let key = format!("codemode-calls:{call_id}");
        let expanded = self.expanded_regions.contains(&key);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .child(self.codemode_disclosure(
                key,
                "codemode-calls-toggle".into(),
                if failures == 0 {
                    format!("Calls · {count}")
                } else {
                    format!("Calls · {count} · {failures} with issues")
                },
                expanded,
                cx,
            ))
            .when(expanded, |el| {
                el.child(
                    div()
                        .debug_selector(|| "codemode-calls-list".into())
                        .flex()
                        .flex_col()
                        .gap_2()
                        .pl_2()
                        .children(summary.calls.iter().enumerate().map(|(ordinal, call)| {
                            self.render_codemode_call(index, call_id, ordinal, call, window, cx)
                        }))
                        .when(summary.calls_omitted > 0, |el| {
                            el.child(
                                div().text_color(theme.TEXT_FAINT).child(format!(
                                    "{} more calls not shown",
                                    summary.calls_omitted
                                )),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_codemode_call(
        &self,
        index: usize,
        call_id: &str,
        ordinal: usize,
        call: &CodemodeCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::global();
        let status = receipt_status(call);
        let key = format!("codemode-call:{call_id}:{ordinal}");
        let expanded = self.expanded_regions.contains(&key);
        let label = receipt_summary(call);
        let duration = format_tool_elapsed(Duration::from_millis(call.duration_ms));
        let mut header = crate::keyboard::button(div().id(key.clone()))
            .aria_expanded(expanded)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_line(&key, cx);
                cx.stop_propagation();
            }));
        header = if classify::is_swarm(&call.tool) {
            swarm_card::render_receipt_row(call, status, duration, header, expanded)
        } else {
            header
                .flex()
                .items_center()
                .min_w_0()
                .gap_2()
                .child(crate::tool_icon::row_badge(tool_name(call), status))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(compact_clock().child(duration))
        };
        div()
            .debug_selector(move || format!("codemode-call-{}", ordinal + 1))
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .when(expanded, |el| {
                let detail = receipt_detail(call);
                el.child(
                    div()
                        .debug_selector(|| "codemode-call-diagnostic".into())
                        .pl_4()
                        .text_color(theme.TEXT_DIM)
                        .child(text_selection::plain(
                            self.transcript_selection.clone(),
                            format!("codemode-call-detail-{index}-{ordinal}"),
                            detail,
                            window,
                            cx,
                        )),
                )
            })
    }

    fn codemode_section(
        &self,
        selector: &'static str,
        key: String,
        title: &'static str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .debug_selector(move || selector.into())
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_family(Theme::global().FONT_AI)
                    .text_color(Theme::global().TEXT_DIM)
                    .child(title),
            )
            .child(text_selection::plain(
                self.transcript_selection.clone(),
                key,
                strip_ansi(body),
                window,
                cx,
            ))
    }

    fn render_codemode_source(
        &self,
        index: usize,
        input: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let code = source(input)?;
        Some(
            div()
                .id(("codemode-source", index))
                .debug_selector(|| "codemode-source".into())
                .min_w_0()
                .child(
                    div()
                        .font_family(Theme::global().FONT_AI)
                        .text_color(Theme::global().TEXT_DIM)
                        .child("Source"),
                )
                .child(crate::code_block::code_block_with_selection(
                    "typescript",
                    &code,
                    window,
                    Some((
                        &self.transcript_selection,
                        format!("codemode-source-{index}").into(),
                        cx,
                    )),
                ))
                .into_any_element(),
        )
    }
}

pub(super) fn screenshot_history() -> Vec<jcode_sdk::HistoryMessage> {
    let single = "result:\nChecks scheduled.\n";
    let multi = "result:\n2 tasks remain.\n";
    let unknown = "result:\nFixture checksum stored.\n";
    let brief = format!("Check the narrow layout before reporting.\n{}", "Compare the native transcript against the compact reference; check widths, spacing and truncation.\n".repeat(49));
    serde_json::from_value(serde_json::json!([
        {
            "role": "tool", "content": "Direct message sent to camel",
            "tool": {"id": "fixture-swarm-direct", "name": "swarm", "duration_ms": 62,
                "input": {"action": "message", "to_session": "camel", "message": "Please check the native control flow before merging."}}
        },
        {
            "role": "user", "timestamp_ms": 1760000000000i64,
            "content": "DM from camel: The native control flow passes. The remaining check is the compact layout."
        },
        {
            "role": "tool", "timestamp_ms": 1760000001094i64,
            "content": format!("{single}\ncalls:\n  #1 swarm ok 39ms 20B\n\n[1 tool call, 0.1s]"),
            "tool": {"id": "fixture-codemode-single", "name": "codemode", "duration_ms": 104,
                "input": {"code": format!("await tools.swarm({{ action: 'spawn', label: 'Narrow layout', prompt: {} }});\nreturn 'Checks scheduled.';", serde_json::json!(brief)), "intent": "Spawn a worker to check the narrow layout"},
                "report_body_bytes": single.len(), "codemode_status": "success", "codemode_calls": [
                    {"tool": "swarm", "action": "spawn", "target": "vole", "direction": "outbound", "status": "success", "duration_ms": 39, "preview": "Check the narrow layout before reporting."}
                ]}
        },
        {
            "role": "tool", "timestamp_ms": 1760000002873i64, "content": unknown,
            "tool": {"id": "fixture-codemode-unknown", "name": "codemode", "duration_ms": 260,
                "input": {"code": "return await tools.fixture_checksum({});", "intent": "Store the fixture checksum"},
                "report_body_bytes": unknown.len(), "codemode_status": "success", "codemode_calls": [
                    {"tool": "fixture_checksum", "status": "success", "duration_ms": 120}
                ]}
        },
        {
            "role": "tool", "timestamp_ms": 1760000004497i64,
            "content": format!("{multi}\ncalls:\n  #1 swarm ok 25ms 64B\n  #2 swarm error 88ms 0B\n  #3 swarm ok 55ms 116B\n  #4 todo ok 24ms 600B\n\n[4 tool calls, 0.3s]"),
            "tool": {"id": "fixture-codemode-multi", "name": "codemode", "duration_ms": 302,
                "input": {"code": "await tools.swarm({ action: 'spawn', label: 'Review left' });\nawait tools.swarm({ action: 'spawn', label: 'Review right' }).catch(() => null);\nawait tools.swarm({ action: 'await_members' });\nawait tools.todo({});\nreturn '2 tasks remain.';", "intent": "Run the remaining checks in parallel"},
                "report_body_bytes": multi.len(), "codemode_status": "success", "codemode_calls": [
                    {"tool": "swarm", "action": "spawn", "target": "horse", "status": "success", "duration_ms": 25, "preview": "Review the left panel"},
                    {"tool": "swarm", "action": "spawn", "target": "koala", "status": "error", "duration_ms": 88, "diagnostic": "Resource not found"},
                    {"tool": "swarm", "action": "await_members", "status": "success", "duration_ms": 55},
                    {"tool": "todo", "status": "success", "duration_ms": 24}
                ]}
        }
    ])).expect("valid tool cards fixture")
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::api::CodemodeStatus;

    fn test_panel(cx: &mut gpui::TestAppContext) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
        cx.add_window_view(|_, cx| {
            Panel::new(
                "tool-cards-test".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        })
    }

    fn single_history() -> jcode_sdk::HistoryMessage {
        screenshot_history().remove(2)
    }

    #[test]
    fn duplicate_error_is_suppressed_but_a_separate_result_with_the_same_text_is_not() {
        let error = Some("checks scheduled");
        assert_eq!(separate_error("error: checks scheduled\n", error), None);
        assert_eq!(separate_error("checks scheduled", error), None);
        assert_eq!(separate_error("result:\nchecks scheduled\n", error), error);
        assert_eq!(separate_error("result:\nother result\n", error), error);
    }

    #[test]
    fn output_boundary_preserves_literal_footer_and_legacy_or_invalid_offsets() {
        let user_body = "result:\nΈτοιμο 🐪\n\ncalls:\n  this is part of the result\n";
        let output = format!("{user_body}\ncalls:\n  #1 swarm ok 3ms 5B\n\n[1 tool call, 0.0s]");
        assert_eq!(report_body(&output, Some(user_body.len())), user_body);
        for boundary in [None, Some("result:\n".len() + 1), Some(output.len() + 1)] {
            assert_eq!(report_body(&output, boundary), output);
        }
    }

    #[test]
    fn screenshot_payload_uses_wire_preview_and_small_todo_return() {
        let entries = screenshot_history();
        let single = entries[2].tool.as_ref().unwrap().codemode.as_ref().unwrap();
        let swarm = single_swarm(single).unwrap();
        assert_eq!(
            swarm.preview.as_deref(),
            Some("Check the narrow layout before reporting.")
        );
        assert_eq!(
            report_body(&entries[2].content, single.report_body_bytes),
            "result:\nChecks scheduled.\n"
        );
        let unknown = &entries[3].tool.as_ref().unwrap().codemode.as_ref().unwrap();
        assert!(primary_call(unknown).is_none());
        assert!(rollup_text(unknown).is_none());
        let multi = entries[4].tool.as_ref().unwrap().codemode.as_ref().unwrap();
        assert_eq!(multi.calls[3].tool, "todo");
        let (labels, hidden) = rollup_labels(multi).unwrap();
        assert!(labels[0].contains("horse"));
        assert!(labels[1].contains("koala"));
        assert_eq!(labels[2], "swarm await");
        assert_eq!(hidden, 1);
        assert_eq!(
            multi.calls[1].diagnostic.as_deref(),
            Some("Resource not found")
        );
        assert_eq!(
            report_body(&entries[4].content, multi.report_body_bytes),
            "result:\n2 tasks remain.\n"
        );
    }

    #[test]
    fn live_tool_done_and_history_share_exact_typed_summary() {
        let entries = screenshot_history();
        for message in &entries[2..] {
            let tool = message.tool.as_ref().unwrap();
            let history_json = serde_json::to_value(tool).unwrap();
            let live: ApiEvent = serde_json::from_value(serde_json::json!({
                "ev": "tool_done", "session_id": "tool-cards-test", "call_id": tool.id,
                "name": tool.name, "output": message.content,
                "codemode_status": history_json["codemode_status"],
                "codemode_calls": history_json["codemode_calls"],
                "report_body_bytes": history_json["report_body_bytes"],
            }))
            .unwrap();
            let ApiEvent::ToolDone {
                codemode, output, ..
            } = live
            else {
                panic!("expected a tool_done event");
            };
            assert_eq!(codemode, tool.codemode);
            assert_eq!(output, message.content);
        }
    }

    #[gpui::test]
    fn codemode_single_swarm_keeps_provenance_and_reports_wrapper_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = test_panel(cx);
        let history = single_history();
        let tool = history.tool.unwrap();
        for event in [
            ApiEvent::ToolStart {
                session_id: "tool-cards-test".into(),
                call_id: tool.id.clone(),
                name: tool.name.clone(),
            },
            ApiEvent::ToolInputDelta {
                session_id: "tool-cards-test".into(),
                call_id: tool.id.clone(),
                delta: tool.input.to_string(),
            },
        ] {
            panel.update(vcx, |panel, cx| panel.apply(&event, cx));
        }
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-header").is_some());
        assert!(vcx.debug_bounds("swarm-codemode-provenance").is_none());
        let mut summary = tool.codemode.unwrap();
        summary.status = CodemodeStatus::Error;
        let body = "error: wrapper aborted after delivery\n";
        let output = format!("{body}\n[1 tool call, 0.1s]");
        summary.report_body_bytes = Some(body.len());
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::ToolDone {
                    session_id: "tool-cards-test".into(),
                    call_id: tool.id.clone(),
                    name: tool.name.clone(),
                    output: output.clone(),
                    error: None,
                    codemode: Some(summary.clone()),
                    ask: None,
                },
                cx,
            )
        });
        vcx.run_until_parked();
        let header = vcx.debug_bounds("tool-swarm-header").unwrap();
        assert!(vcx.debug_bounds("tool-output-size").is_some());
        assert!(vcx.debug_bounds("tool-icon-failed").is_some());
        for width in [480., 1250.] {
            vcx.simulate_window_resize(vcx.window_handle(), gpui::size(px(width), px(720.)));
            vcx.run_until_parked();
            let header = vcx.debug_bounds("tool-swarm-header").unwrap();
            let provenance = vcx.debug_bounds("swarm-codemode-provenance").unwrap();
            let preview = vcx.debug_bounds("tool-swarm-preview").unwrap();
            let tokens = vcx.debug_bounds("tool-output-size").unwrap();
            assert!(preview.size.width > px(0.));
            assert!(preview.right() <= provenance.left() && tokens.right() <= header.right());
        }
        assert_eq!(
            vcx.debug_bounds("tool-swarm-header").unwrap().size.height,
            header.size.height
        );
        let center = vcx.debug_bounds("tool-swarm-header").unwrap().center();
        vcx.simulate_click(center, gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-result-toggle").is_some());
        assert!(vcx.debug_bounds("codemode-source-toggle").is_some());
        assert!(vcx.debug_bounds("codemode-source").is_none());
        assert!(vcx.debug_bounds("codemode-call-1").is_none());
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-source").is_none());

        let mut saved = single_history();
        saved.content = output;
        let stored_tool = saved.tool.as_mut().unwrap();
        stored_tool.id = "stored-wrapper".into();
        stored_tool.codemode = Some(summary);
        let saved = serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap();
        let (panel, vcx) = test_panel(cx);
        panel.update(vcx, |panel, cx| panel.load_history(vec![saved], vec![], cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-codemode-provenance").is_some());
        assert!(vcx.debug_bounds("tool-icon-failed").is_some());

        let mut stored = screenshot_history().pop().unwrap();
        let stored_tool = stored.tool.as_mut().unwrap();
        stored_tool.name = "exec".into();
        let body = "result:\nResult stored (605000 bytes). Use read_result.\n";
        let summary = stored_tool.codemode.as_mut().unwrap();
        summary.status = CodemodeStatus::Success;
        summary.report_body_bytes = Some(body.len());
        stored.content = format!("{body}\n[2 tool calls, 0.1s]");
        let (panel, vcx) = test_panel(cx);
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![stored], vec![], cx);
            panel.toggle_line("fixture-codemode-multi", cx);
            panel.toggle_line("codemode-result:fixture-codemode-multi", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-stored-result").is_some());
        assert!(vcx.debug_bounds("codemode-error").is_none());
    }

    #[gpui::test]
    fn codemode_replay_lists_calls_in_dispatch_order_without_replacing_the_result(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = test_panel(cx);
        let history = screenshot_history().pop().unwrap();
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![history], vec![], cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-failure").is_some());
        assert!(vcx.debug_bounds("operation-group-receipts").is_none());
        assert!(vcx.debug_bounds("codemode-result").is_none());
        assert!(vcx.debug_bounds("codemode-source").is_none());
        let toggle = vcx.debug_bounds("tool-group-header").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        let first = vcx.debug_bounds("codemode-call-1").unwrap();
        let second = vcx.debug_bounds("codemode-call-2").unwrap();
        assert!(first.bottom() <= second.top());
        assert!(vcx.debug_bounds("codemode-call-diagnostic").is_none());
        vcx.simulate_click(second.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-call-diagnostic").is_some());
        let result = vcx.debug_bounds("codemode-result-toggle").unwrap();
        vcx.simulate_click(result.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-result").is_some());
        let source = vcx.debug_bounds("codemode-source-toggle").unwrap();
        vcx.simulate_click(source.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-source").is_some());
        assert!(vcx.debug_bounds("tool-group-stats").is_some());
    }

    #[gpui::test]
    fn codemode_groups_batch_receipts_identically_after_history_restore(
        cx: &mut gpui::TestAppContext,
    ) {
        let history = tool_group::screenshot_history().remove(1);
        let tool = history.tool.as_ref().unwrap();
        for restored in [false, true] {
            let (panel, vcx) = test_panel(cx);
            panel.update(vcx, |panel, cx| {
                if restored {
                    panel.load_history(vec![history.clone()], vec![], cx);
                } else {
                    let session_id = panel.session_id.clone();
                    panel.apply(
                        &ApiEvent::ToolStart {
                            session_id: session_id.clone(),
                            call_id: tool.id.clone(),
                            name: tool.name.clone(),
                        },
                        cx,
                    );
                    panel.apply(
                        &ApiEvent::ToolInputDelta {
                            session_id: session_id.clone(),
                            call_id: tool.id.clone(),
                            delta: tool.input.to_string(),
                        },
                        cx,
                    );
                    panel.apply(
                        &ApiEvent::ToolDone {
                            session_id,
                            call_id: tool.id.clone(),
                            name: tool.name.clone(),
                            output: history.content.clone(),
                            error: None,
                            codemode: tool.codemode.clone(),
                            ask: None,
                        },
                        cx,
                    );
                }
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("tool-group-failure").is_some());
            assert!(vcx.debug_bounds("operation-group-receipts").is_none());
            let header = vcx.debug_bounds("tool-group-header").unwrap();
            vcx.simulate_click(header.center(), gpui::Modifiers::none());
            vcx.run_until_parked();
            let first = vcx.debug_bounds("codemode-call-1").unwrap();
            let second = vcx.debug_bounds("codemode-call-2").unwrap();
            assert!(first.bottom() <= second.top());
            assert!(vcx.debug_bounds("codemode-call-diagnostic").is_none());
            vcx.simulate_click(second.center(), gpui::Modifiers::none());
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("codemode-call-diagnostic").is_some());
        }
    }

    #[gpui::test]
    fn codemode_noop_partial_and_legacy_do_not_infer_swarm_from_the_script(
        cx: &mut gpui::TestAppContext,
    ) {
        for mode in ["noop", "partial", "interrupted", "legacy"] {
            let (panel, vcx) = test_panel(cx);
            let mut history = single_history();
            let tool = history.tool.as_mut().unwrap();
            match mode {
                "noop" => tool.codemode.as_mut().unwrap().calls.clear(),
                "partial" => tool.codemode.as_mut().unwrap().calls_omitted = 1,
                "interrupted" => {
                    tool.codemode.as_mut().unwrap().calls[0].status =
                        CodemodeCallStatus::Interrupted
                }
                "legacy" => tool.codemode = None,
                _ => unreachable!(),
            }
            let call_id = tool.id.clone();
            panel.update(vcx, |panel, cx| {
                panel.load_history(vec![history], vec![], cx);
                panel.toggle_line(&call_id, cx);
            });
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("swarm-codemode-provenance").is_none(),
                "{mode}"
            );
            assert!(
                vcx.debug_bounds(if mode == "partial" {
                    "tool-group-header"
                } else {
                    "tool-inline"
                })
                .is_some(),
                "{mode}"
            );
            let compact = matches!(mode, "partial" | "interrupted");
            assert_eq!(
                vcx.debug_bounds("codemode-result-toggle").is_some(),
                compact,
                "{mode}"
            );
            assert_eq!(
                vcx.debug_bounds("codemode-source").is_some(),
                !compact,
                "{mode}"
            );
            assert_eq!(
                vcx.debug_bounds("codemode-no-calls").is_some(),
                mode == "noop"
            );
        }
    }
}
