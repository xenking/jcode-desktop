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

/// Whether a `codemode` or `batch` call draws as a group of its inner calls.
/// Any recorded inner call makes a group, also while the call runs, so the row
/// never changes shape when it finishes. A script whose only call was one
/// swarm action keeps the swarm card it always had.
pub(super) fn grouped(name: &str, summary: &CodemodeSummary) -> bool {
    let calls = summary.calls.len().saturating_add(summary.calls_omitted);
    calls > 0 && (!classify::is_codemode(name) || single_swarm(summary).is_none())
}

pub(super) fn tool_name(call: &CodemodeCall) -> &str {
    call.tool.trim_start_matches("functions.")
}

/// The one call of a script that did nothing but update the todo list. Its
/// group header wears the todo badge.
pub(super) fn single_todo(summary: &CodemodeSummary) -> Option<&CodemodeCall> {
    let [call] = summary.calls.as_slice() else {
        return None;
    };
    (summary.calls_omitted == 0 && tool_name(call) == "todo").then_some(call)
}

/// Whether an inner call's row would only repeat its group header: the same
/// tool, no arguments, no duration and nothing to open.
fn repeats_header(summary: &CodemodeSummary, call: &CodemodeCall) -> bool {
    single_todo(summary).is_some()
        && receipt_status(call) == crate::tool_icon::Status::Succeeded
        && receipt_title(call).is_empty()
        && settled_elapsed(Duration::from_millis(call.duration_ms)).is_none()
        && receipt_detail(call).is_empty()
}

/// The inner calls that get a row of their own.
fn listed_calls(summary: &CodemodeSummary) -> impl Iterator<Item = (usize, &CodemodeCall)> {
    summary
        .calls
        .iter()
        .enumerate()
        .filter(|(_, call)| !repeats_header(summary, call))
}

pub(super) fn single_swarm(summary: &CodemodeSummary) -> Option<&CodemodeCall> {
    let [call] = summary.calls.as_slice() else {
        return None;
    };
    (summary.calls_omitted == 0
        && classify::is_swarm(&call.tool)
        && call.action.is_some()
        && !matches!(
            call.status,
            CodemodeCallStatus::Interrupted | CodemodeCallStatus::Running
        ))
    .then_some(call)
}

pub(super) fn receipt_status(call: &CodemodeCall) -> crate::tool_icon::Status {
    use crate::tool_icon::Status;
    match call.status {
        CodemodeCallStatus::Success => Status::Succeeded,
        CodemodeCallStatus::Error => Status::Failed,
        CodemodeCallStatus::Interrupted => Status::Cancelled,
        CodemodeCallStatus::Running => Status::Running,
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
        summary.and_then(single_swarm).map(receipt_status),
    )
}

/// The arguments a standalone call to this tool would have shown: its intent,
/// its primary argument and its action, as the receipt recorded them.
pub(super) fn receipt_input(call: &CodemodeCall) -> String {
    let mut input = serde_json::Map::new();
    if let Some(intent) = &call.intent {
        input.insert("intent".into(), intent.clone().into());
    }
    match (&call.subject, &call.preview) {
        (Some(subject), _) => {
            input.insert(subject.key.clone(), subject.value.clone().into());
        }
        // Receipts recorded before subjects kept only the command name.
        (None, Some(preview)) if tool_name(call) == "bash" => {
            input.insert("command".into(), preview.clone().into());
        }
        _ => {}
    }
    if let Some(action) = &call.action {
        input.insert("action".into(), action.clone().into());
    }
    serde_json::Value::Object(input).to_string()
}

/// The title of an inner call's row: the title the same call made directly
/// would have.
pub(super) fn receipt_title(call: &CodemodeCall) -> String {
    tool_row_summary(tool_name(call), &receipt_input(call))
}

pub(super) fn render_rollup(summary: &CodemodeSummary) -> Option<gpui::Div> {
    let mut calls = summary.calls.iter().filter(|call| match tool_name(call) {
        "swarm" => call.action.is_some(),
        "todo" | "bash" | "read" | "edit" | "agentgrep" | "bg" => true,
        _ => false,
    });
    let (first, second) = (calls.next()?, calls.next()?);
    let theme = Theme::global();
    Some(
        div()
            .debug_selector(|| "codemode-rollup".into())
            .min_w_0()
            .max_w(gpui::relative(0.28))
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(11.))
            .text_color(theme.TEXT_DIM)
            .children(
                [first, second]
                    .into_iter()
                    .chain(calls.take(1))
                    .map(|call| {
                        let name = tool_name(call);
                        let detail = if name == "swarm" {
                            swarm_card::from_codemode(call, "").receipt_peer()
                        } else {
                            call.action.clone().unwrap_or_default()
                        };
                        let label = match detail.as_str() {
                            "" => name.to_owned(),
                            "await_members" if name == "swarm" => "swarm await".to_owned(),
                            _ => format!("{name} {detail}"),
                        };
                        let status = receipt_status(call);
                        let failed = matches!(
                            status,
                            crate::tool_icon::Status::Failed | crate::tool_icon::Status::Cancelled
                        );
                        div()
                            .debug_selector(move || {
                                if failed {
                                    "codemode-chip-with-issue"
                                } else {
                                    "codemode-chip"
                                }
                                .into()
                            })
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .rounded_full()
                            .bg(theme.INLINE_CODE_BG)
                            .when(failed, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme.ERROR)
                                        .child(status.glyph()),
                                )
                            })
                            .child(div().min_w_0().truncate().child(label))
                    }),
            ),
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
    let subject = call
        .subject
        .as_ref()
        .map(|subject| format!("{}: {}", subject.key, subject.value));
    let mut parts = [
        call.diagnostic.clone(),
        subject,
        call.preview.clone().filter(|_| tool_name(call) != "bash"),
    ]
    .into_iter()
    .flatten()
    .map(|part| strip_ansi(&part))
    .collect::<Vec<_>>();
    parts.dedup();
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
        Some(result) => result.trim_end_matches('\n'),
        None => report.trim_end_matches('\n'),
    }
}

/// With inner calls listed, the script's result and source fold away behind
/// their own disclosures.
fn compact_details(summary: Option<&CodemodeSummary>) -> bool {
    summary.is_some_and(|summary| !summary.calls.is_empty() || summary.calls_omitted != 0)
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
    if let Some(summary) =
        summary.filter(|summary| compact_details(Some(summary)) && single_swarm(summary).is_none())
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
    for (ordinal, call) in listed_calls(summary) {
        let title = format!(
            "{} {} {}",
            receipt_status(call).glyph(),
            tool_name(call),
            receipt_title(call)
        );
        rows.push((
            format!("codemode-call-title-{index}-{ordinal}"),
            title.trim_end().to_owned(),
        ));
        let detail = receipt_detail(call);
        if !detail.is_empty() && regions.contains(&format!("codemode-call:{call_id}:{ordinal}")) {
            rows.push((format!("codemode-call-detail-{index}-{ordinal}"), detail));
        }
    }
    rows
}

pub(super) fn batch_detail_segments(
    index: usize,
    call_id: &str,
    output: &str,
    error: Option<&str>,
    summary: &CodemodeSummary,
    regions: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    if let Some(error) = error {
        rows.push((format!("codemode-error-{index}"), strip_ansi(error)));
    }
    rows.extend(receipt_segments(index, call_id, summary, regions));
    if has_batch_result(output, error) && regions.contains(&format!("codemode-result:{call_id}")) {
        rows.push((format!("codemode-result-{index}"), strip_ansi(output)));
    }
    rows
}

fn has_batch_result(output: &str, error: Option<&str>) -> bool {
    !output.is_empty() && (error.is_none() || separate_error(output, error).is_some())
}

impl Panel {
    /// Show the inner calls of a running `codemode` or `batch` call as they
    /// start and finish, also after the call moved to the background. Live
    /// snapshots travel on their own stream and can land after the call's
    /// result: one that adds nothing to a settled list is stale.
    pub(super) fn apply_tool_receipts(
        &mut self,
        call_id: &str,
        snapshot: &CodemodeSummary,
    ) -> bool {
        let settled = self.codemode_summaries.get(call_id).is_some_and(|known| {
            known.calls.len() >= snapshot.calls.len()
                && !known
                    .calls
                    .iter()
                    .any(|call| call.status == CodemodeCallStatus::Running)
        });
        if !settled {
            self.codemode_summaries
                .insert(call_id.to_owned(), Box::new(snapshot.clone()));
            self.transcript_derived = None;
        }
        !settled
    }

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
                    // Under its disclosure the label is already on screen.
                    (!compact).then_some(heading),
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
                    this.render_codemode_source(index, input, !compact, window, cx)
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
                el.child(self.render_wrapper_error(index, "Codemode error", error, window, cx))
            })
            // A single swarm call is the swarm card itself: no list repeats it.
            .children(
                summary
                    .filter(|summary| single_swarm(summary).is_none())
                    .and_then(|summary| {
                        if compact_details(Some(summary)) {
                            self.render_group_receipts(index, call_id, summary, window, cx)
                                .map(IntoElement::into_any_element)
                        } else {
                            Some(
                                div()
                                    .debug_selector(|| "codemode-no-calls".into())
                                    .text_color(theme.TEXT_FAINT)
                                    .child("No tools were called")
                                    .into_any_element(),
                            )
                        }
                    }),
            )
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

    fn render_wrapper_error(
        &self,
        index: usize,
        title: &'static str,
        error: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        self.codemode_section(
            "codemode-error",
            format!("codemode-error-{index}"),
            Some(title),
            error,
            window,
            cx,
        )
        .text_color(Theme::global().ERROR)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_batch_group_detail(
        &self,
        index: usize,
        call_id: &str,
        output: &str,
        error: Option<&str>,
        summary: &CodemodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let receipts = self.render_group_receipts(index, call_id, summary, window, cx);
        let result = has_batch_result(output, error).then(|| {
            self.render_codemode_section(call_id, "result", "Result", true, cx, |panel, cx| {
                panel
                    .codemode_section(
                        "batch-result",
                        format!("codemode-result-{index}"),
                        None,
                        output,
                        window,
                        cx,
                    )
                    .into_any_element()
            })
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(error, |el, error| {
                el.child(self.render_wrapper_error(index, "Batch error", error, window, cx))
            })
            .children(receipts)
            .children(result)
            .into_any_element()
    }

    pub(super) fn render_group_receipts(
        &self,
        index: usize,
        call_id: &str,
        summary: &CodemodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let rows = listed_calls(summary)
            .map(|(ordinal, call)| {
                self.render_codemode_call(index, call_id, ordinal, call, window, cx)
            })
            .collect::<Vec<_>>();
        (!rows.is_empty() || summary.calls_omitted != 0).then(|| {
            div()
                .debug_selector(|| "operation-group-receipts".into())
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
                .when(summary.calls_omitted != 0, |el| {
                    el.child(
                        div()
                            .text_color(Theme::global().TEXT_DIM)
                            .child(format!("{} more calls not recorded", summary.calls_omitted,)),
                    )
                })
        })
    }

    /// One inner call, drawn as the row the same call made directly would be:
    /// the tool pill with its status, the call's own title, its duration and
    /// time of day. Clicking it shows what the receipt recorded.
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
        let duration = settled_elapsed(Duration::from_millis(call.duration_ms));
        // The group header already shows the time of day its call started.
        let header_time = self
            .tool_wall_times
            .get(call_id)
            .and_then(|(start, finish)| start.or(*finish))
            .and_then(tool_clock_label);
        let started = call
            .started_at_ms
            .and_then(tool_clock_label)
            .filter(|label| Some(label) != header_time.as_ref());
        // In a narrow window every inner call gives its metrics' room to its
        // title, the swarm row included.
        let clock = (window.viewport_size().width >= px(500.)
            && (duration.is_some() || started.is_some()))
        .then(|| {
            compact_clock()
                .gap_2()
                .children(duration.map(|duration| {
                    div()
                        .debug_selector(|| "tool-duration".into())
                        .child(duration)
                }))
                .children(started.map(tool_wall_clock))
                .into_any_element()
        });
        let header = crate::keyboard::button(div().id(key.clone()))
            .aria_expanded(expanded)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_line(&key, cx);
                cx.stop_propagation();
            }));
        let header = if classify::is_swarm(&call.tool) {
            swarm_card::render_receipt_row(call, status, clock, header, expanded)
        } else {
            header
                .flex()
                .flex_row()
                .items_center()
                .min_w_0()
                .gap_2()
                .px_1()
                .py(px(2.0))
                .text_size(px(14.0))
                .line_height(px(18.0))
                .child(crate::tool_icon::row_badge(tool_name(call), status))
                .child(
                    div()
                        .debug_selector(|| "tool-summary".into())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.TOOL_TEXT)
                        .child(receipt_title(call)),
                )
                .children(compact_tool_metadata(None, clock))
        };
        div()
            .debug_selector(move || format!("codemode-call-{}", ordinal + 1))
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .when(expanded, |el| {
                let detail = receipt_detail(call);
                el.when(!detail.is_empty(), |el| {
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
            })
    }

    fn codemode_section(
        &self,
        selector: &'static str,
        key: String,
        title: Option<&'static str>,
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
            .children(title.map(|title| {
                div()
                    .debug_selector(|| "codemode-section-heading".into())
                    .font_family(Theme::global().FONT_AI)
                    .text_color(Theme::global().TEXT_DIM)
                    .child(title)
            }))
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
        heading: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let code = source(input)?;
        Some(
            div()
                .id(("codemode-source", index))
                .debug_selector(|| "codemode-source".into())
                .min_w_0()
                .children(heading.then(|| {
                    div()
                        .debug_selector(|| "codemode-section-heading".into())
                        .font_family(Theme::global().FONT_AI)
                        .text_color(Theme::global().TEXT_DIM)
                        .child("Source")
                }))
                .child(crate::code_block::code_block_with_selection(
                    "typescript",
                    &code,
                    true,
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
        },
        {
            "role": "tool", "timestamp_ms": 1760000005022i64, "content": "result:\nTodo updated.\n",
            "tool": {"id": "fixture-codemode-todo", "name": "codemode", "duration_ms": 47,
                "input": {"code": "return await tools.todo({action: 'list'});", "intent": "List active tasks"},
                "codemode_status": "success", "codemode_calls": [
                    {"tool": "todo", "action": "list", "status": "success", "duration_ms": 22, "preview": "List active tasks"}
                ]}
        },
        {
            "role": "tool", "timestamp_ms": 1760000006011i64, "content": "result:\nTodo list is up to date.\n",
            "tool": {"id": "fixture-codemode-bare-todo", "name": "codemode", "duration_ms": 31,
                "input": {"code": "const before = await tools.todo({}); const open = before.todos.filter(t => t.status !== 'completed'); if (open.length === 0) { return 'Todo list is up to date.'; } await tools.todo({ action: 'update', todos: open.map(t => ({ id: t.id, content: t.content, status: 'in_progress' })) }); return open.length + ' tasks remain open.';", "intent": "Check the todo list is up to date"},
                "report_body_bytes": 33, "codemode_status": "success", "codemode_calls": [
                    {"tool": "todo", "status": "success", "duration_ms": 0}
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

    fn history_call(id: &str) -> jcode_sdk::HistoryMessage {
        screenshot_history()
            .into_iter()
            .find(|message| message.tool.as_ref().is_some_and(|tool| tool.id == id))
            .unwrap_or_else(|| panic!("missing fixture tool call {id}"))
    }

    fn single_history() -> jcode_sdk::HistoryMessage {
        history_call("fixture-codemode-single")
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
    fn a_result_ends_with_its_last_line_and_empty_details_say_nothing() {
        assert_eq!(
            display_result("result:\nChecks scheduled.\n"),
            "Checks scheduled."
        );
        assert_eq!(display_result("result:\n\n"), "\"\"");
        assert_eq!(
            display_result("console:\nlog line\n\n"),
            "console:\nlog line"
        );
        let bare = serde_json::from_value(
            serde_json::json!({"tool": "todo", "status": "success", "duration_ms": 0}),
        )
        .unwrap();
        assert_eq!(receipt_detail(&bare), "");
        assert_eq!(receipt_title(&bare), "");
        let failed = serde_json::from_value(serde_json::json!({"tool": "todo", "status": "error", "duration_ms": 0, "diagnostic": "No such task"}))
            .unwrap();
        assert_eq!(receipt_detail(&failed), "No such task");
    }

    #[test]
    fn only_a_bare_lone_todo_call_repeats_its_group_header() {
        let call =
            |value: serde_json::Value| -> CodemodeCall { serde_json::from_value(value).unwrap() };
        let summary = |calls: Vec<CodemodeCall>| -> CodemodeSummary {
            serde_json::from_value(serde_json::json!({
                "codemode_status": "success", "codemode_calls": calls
            }))
            .unwrap()
        };
        let bare =
            call(serde_json::json!({"tool": "todo", "status": "success", "duration_ms": 40}));
        assert!(repeats_header(&summary(vec![bare.clone()]), &bare));
        assert!(!repeats_header(
            &summary(vec![bare.clone(), bare.clone()]),
            &bare
        ));
        let slow =
            call(serde_json::json!({"tool": "todo", "status": "success", "duration_ms": 2000}));
        assert!(!repeats_header(&summary(vec![slow.clone()]), &slow));
        let titled = call(
            serde_json::json!({"tool": "todo", "status": "success", "duration_ms": 0, "intent": "Track it"}),
        );
        assert!(!repeats_header(&summary(vec![titled.clone()]), &titled));
        let failed = call(serde_json::json!({"tool": "todo", "status": "error", "duration_ms": 0}));
        assert!(!repeats_header(&summary(vec![failed.clone()]), &failed));
        let bash = call(serde_json::json!({"tool": "bash", "status": "success", "duration_ms": 0}));
        assert!(!repeats_header(&summary(vec![bash.clone()]), &bash));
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
        assert!(single_swarm(unknown).is_none());
        assert!(grouped("codemode", unknown));
        let multi = entries[4].tool.as_ref().unwrap().codemode.as_ref().unwrap();
        assert_eq!(multi.calls[3].tool, "todo");
        assert!(grouped("codemode", multi));
        assert!(!grouped("codemode", single));
        assert_eq!(
            multi.calls[1].diagnostic.as_deref(),
            Some("Resource not found")
        );
        assert_eq!(
            report_body(&entries[4].content, multi.report_body_bytes),
            "result:\n2 tasks remain.\n"
        );
    }

    #[gpui::test]
    fn single_todo_uses_a_native_badge_on_its_group(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = test_panel(cx);
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![history_call("fixture-codemode-todo")], vec![], cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-header").is_some());
        assert!(vcx.debug_bounds("codemode-native-todo").is_some());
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
                    memory: None,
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

        let mut stored = history_call("fixture-codemode-multi");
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
        let history = history_call("fixture-codemode-multi");
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![history], vec![], cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-failure").is_some());
        assert!(vcx.debug_bounds("codemode-chip-with-issue").is_some());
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
        let history = tool_group::fixture_row("call_batch");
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
                            memory: None,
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
                vcx.debug_bounds(if matches!(mode, "partial" | "interrupted") {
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
