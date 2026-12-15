//! One-line summaries of tool calls and how long they took.
use super::*;
use jcode_sdk::api::{CodemodeCallStatus, CodemodeSummary};

/// The human-readable intent of a tool call, with a useful argument fallback.
#[cfg(test)]
pub(super) fn tool_summary(input: &str) -> String {
    condense(&tool_summary_full(input), 90)
}

/// The same intent, complete. Collapsing it is a paint decision
/// (`expandable::TITLE`), so the text is never lost on the way in.
pub(super) fn tool_summary_full(input: &str) -> String {
    if let Some(summary) = tool_streaming::summary(input) {
        return summary.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if serde_json::from_str::<serde_json::Value>(input).is_ok() {
        if is_empty_arguments(input) {
            return String::new();
        }
        input.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        // The name already identifies the tool. Do not fill its header with
        // unfinished JSON while waiting for a useful argument to complete.
        String::new()
    }
}

/// A call made without arguments has nothing to add to its tool's name.
fn is_empty_arguments(input: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(input) {
        Ok(serde_json::Value::Object(arguments)) => arguments.is_empty(),
        Ok(serde_json::Value::Null) => true,
        _ => false,
    }
}

pub(super) fn skill_tool_summary(name: &str, input: &str) -> Option<String> {
    let name = name.strip_prefix("functions.").unwrap_or(name);
    if !matches!(name, "skill_manage" | "skill" | "Skill" | "read") {
        return None;
    }
    let args: serde_json::Value = serde_json::from_str(input).ok()?;
    let text = |key: &str| args.get(key).and_then(serde_json::Value::as_str);
    if name == "read" {
        let path = std::path::Path::new(text("file_path")?);
        if path.file_name()?.to_str()? != "SKILL.md" {
            return None;
        }
        return Some(match path.parent().and_then(std::path::Path::file_name) {
            Some(folder) => format!("Read skill file · {}/SKILL.md", folder.to_string_lossy()),
            None => "Read skill file · SKILL.md".into(),
        });
    }
    let verb = match text("action")? {
        "load" => "Loaded skill",
        "read" => "Read skill",
        _ => return None,
    };
    let skill = text("name")?.trim().trim_start_matches('/');
    (!skill.is_empty()).then(|| format!("{verb} /{skill}"))
}

pub(super) fn completed_tool_summary(name: &str, input: &str, succeeded: bool) -> String {
    if succeeded && let Some(summary) = skill_tool_summary(name, input) {
        return summary;
    }
    tool_row_summary(name, input)
}

pub(super) fn tool_row_summary(name: &str, input: &str) -> String {
    if name.trim_start_matches("functions.") == "memory" {
        return memory_tool_summary(input);
    }
    if name == "bg"
        && serde_json::from_str::<serde_json::Value>(input)
            .ok()
            .and_then(|v| v.get("intent").and_then(|v| v.as_str()).map(str::to_owned))
            .is_none()
    {
        "Background task".into()
    } else if matches!(name.trim_start_matches("functions."), "codemode" | "exec")
        && tool_streaming::summary(input).is_none()
    {
        script_summary(input)
    } else {
        tool_summary_full(input)
    }
}

/// A script sent without an intent, as Codex's native `exec` does, is titled
/// by its first statement. Its arguments are one long JSON string otherwise.
fn script_summary(input: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        return String::new();
    };
    let line = value
        .get("code")
        .and_then(|code| code.as_str())
        .and_then(|code| code.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("");
    let line = line.strip_prefix("return ").unwrap_or(line);
    let line = line.strip_prefix("await ").unwrap_or(line);
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a `memory` call did, in the same words the TUI row uses: the raw
/// arguments would otherwise read as `remember: <the whole note>` or as
/// `recall` with no query, because `action` is not a summary field.
pub(super) fn memory_tool_summary(input: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        return tool_summary_full(input);
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
    };
    match text("action") {
        "remember" => {
            let content = text("content");
            if content.is_empty() {
                "remember".into()
            } else {
                format!("remember: {}", condense(content, 90))
            }
        }
        "recall" => {
            let query = text("query");
            if query.is_empty() {
                "recall (recent)".into()
            } else {
                format!("recall '{}'", condense(query, 80))
            }
        }
        "search" => {
            let query = text("query");
            if query.is_empty() {
                "search".into()
            } else {
                format!("search '{}'", condense(query, 80))
            }
        }
        "forget" => {
            let id = text("id");
            if id.is_empty() {
                "forget".into()
            } else {
                format!("forget {id}")
            }
        }
        "tag" => {
            let id = text("id");
            if id.is_empty() {
                "tag".into()
            } else {
                format!("tag {id}")
            }
        }
        "list" => "list memories".into(),
        "link" => "link memories".into(),
        "related" => "related memories".into(),
        action if !action.is_empty() => action.to_string(),
        _ => tool_summary_full(input),
    }
}

/// Expanded tool detail: the invocation and complete ANSI-free output.
pub(super) fn tool_detail(name: &str, input: &str, output: &str) -> String {
    tool_output::ToolDetail::new(name, input, output, None).into_text()
}

pub(super) type HistoryToolTimes = HashMap<String, (Option<i64>, Option<i64>, Option<Duration>)>;

pub(super) fn history_tool_times(messages: &[jcode_sdk::HistoryMessage]) -> HistoryToolTimes {
    messages
        .iter()
        .filter_map(|message| {
            let tool = message.tool.as_ref()?;
            let finish = message.timestamp_ms;
            let duration = tool.duration_ms.map(Duration::from_millis);
            let start = finish
                .zip(tool.duration_ms.and_then(|ms| i64::try_from(ms).ok()))
                .and_then(|(finish, duration)| finish.checked_sub(duration));
            Some((tool.id.clone(), (start, finish, duration)))
        })
        .collect()
}

impl Panel {
    pub(super) fn tool_clock(
        &self,
        index: usize,
        call_id: &str,
        finished: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let time = self
            .tool_wall_times
            .get(call_id)
            .and_then(|(start, finish)| start.or(*finish))
            .and_then(|ms| self.transcript_clock_label(ms, index));
        let elapsed = if finished {
            self.tool_durations
                .get(call_id)
                .and_then(|duration| settled_elapsed(*duration))
                .map(IntoElement::into_any_element)
        } else {
            self.tool_started
                .get(call_id)
                .map(|&since| self.elapsed_clock(call_id, since, cx))
        };
        row_clock(elapsed, time)
    }

    pub(super) fn background_row_clock(
        &self,
        index: usize,
        row_id: &str,
        task_id: &str,
        output: &str,
        duration_hint: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use jcode_sdk::api::BackgroundTaskStatus;

        let (mut start, mut duration, mut running) = background_task::reported_timing(output);
        let mut since = None;
        if let Some(job) = self
            .background_jobs
            .tasks
            .iter()
            .find(|job| job.task_id == task_id)
        {
            start = background_task::timestamp(&job.started_at).or(start);
            running = job.status == BackgroundTaskStatus::Running;
            if running {
                since = self.background_jobs.started_at(task_id);
            } else {
                duration = job
                    .duration_secs
                    .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
                    .or(duration);
            }
        }
        let elapsed = if running {
            since
                .or_else(|| {
                    let elapsed = chrono::Utc::now()
                        .timestamp_millis()
                        .saturating_sub(start?)
                        .max(0);
                    Instant::now().checked_sub(Duration::from_millis(elapsed as u64))
                })
                .map(|since| self.elapsed_clock(row_id, since, cx))
        } else {
            duration
                .or_else(|| duration_hint.and_then(background_task::seconds))
                .and_then(settled_elapsed)
                .map(|label| label.into_any_element())
        };
        row_clock(
            elapsed,
            start.and_then(|ms| self.transcript_clock_label(ms, index)),
        )
    }

    fn elapsed_clock(&self, id: &str, since: Instant, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.running_tool_tickers
            .borrow_mut()
            .get(
                &format!("clock:{id}"),
                crate::pulse_text::Kind::Elapsed {
                    since,
                    format: format_tool_elapsed,
                },
                cx,
            )
            .into_any_element()
    }
}

fn row_clock(elapsed: Option<gpui::AnyElement>, time: Option<String>) -> Option<gpui::AnyElement> {
    (elapsed.is_some() || time.is_some()).then(|| {
        compact_clock()
            .gap_2()
            .children(
                elapsed.map(|value| div().debug_selector(|| "tool-duration".into()).child(value)),
            )
            .children(time.map(tool_wall_clock))
            .into_any_element()
    })
}

pub(super) fn compact_clock() -> gpui::Div {
    div()
        .debug_selector(|| "tool-elapsed".into())
        .flex_none()
        .flex()
        .items_center()
        .whitespace_nowrap()
        .text_size(px(11.0))
        .text_color(Theme::global().TEXT_FAINT)
}

pub(super) fn tool_wall_clock(label: String) -> gpui::Div {
    response_stats::transcript_time()
        .debug_selector(|| "tool-wall-clock".into())
        .child(response_stats::transcript_time_text(label))
}

pub(super) fn tool_clock_label(ms: i64) -> Option<String> {
    response_stats::transcript_clock(ms, None, chrono::Local::now().date_naive(), &chrono::Local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_arguments_has_no_summary() {
        for input in ["{}", " { } ", "null"] {
            assert_eq!(tool_row_summary("todo", input), "", "{input}");
        }
        assert_ne!(tool_row_summary("todo", r#"{"action":"list"}"#), "");
    }

    #[test]
    fn tool_detail_omits_null_arguments_but_keeps_false_and_zero() {
        let detail = tool_detail(
            "bash",
            r#"{"command":"pwd","notify":null,"wake":false,"timeout":0}"#,
            "",
        );
        assert!(detail.contains("command: pwd"));
        assert!(detail.contains("wake: false"));
        assert!(detail.contains("timeout: 0"));
        assert!(!detail.contains("notify"));
    }

    /// A reload shows the outcome the live row showed: a failed call keeps
    /// its failure mark and error line, from the stored record and from the
    /// bridge's history alike.
    #[test]
    fn a_reloaded_failed_call_keeps_its_failure_and_error_line() {
        use crate::tool_icon::Status;
        use jcode_base::message::{ContentBlock, Role};
        let rows = |messages: Vec<jcode_sdk::HistoryMessage>| {
            let (items, _) = crate::panel::history_items::build(messages, Vec::new());
            items
                .into_iter()
                .filter_map(|item| match item {
                    Item::Tool {
                        name,
                        done,
                        error,
                        output,
                        ..
                    } => Some((
                        tool_row_status(&name, done, error.as_deref(), &output, None, None),
                        error,
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let expected = [
            (Status::Succeeded, None),
            (Status::Failed, Some("Error: missing content".to_owned())),
        ];
        let mut session =
            jcode_base::session::Session::create_with_id("reloaded-failure".into(), None, None);
        for (id, failed, content) in [
            ("ok", None, "Saved 1 preference"),
            ("bad", Some(true), "Error: missing content"),
        ] {
            session.add_message(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: id.into(),
                    name: "memory".into(),
                    input: serde_json::json!({"action": "remember"}),
                    thought_signature: None,
                }],
            );
            session.add_message(
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id.into(),
                    content: content.into(),
                    is_error: failed,
                }],
            );
        }
        assert_eq!(rows(crate::persisted_history::render(&session).0), expected);
        let bridge: Vec<jcode_sdk::HistoryMessage> = serde_json::from_value(serde_json::json!([
            {"role":"tool", "content":"Saved 1 preference",
             "tool":{"id":"ok", "name":"memory", "input":{}}},
            {"role":"tool", "content":"Error: missing content",
             "tool":{"id":"bad", "name":"memory", "input":{}, "is_error":true}}
        ]))
        .unwrap();
        assert_eq!(rows(bridge), expected);
    }

    #[test]
    fn history_tool_times_reconstruct_start_and_preserve_missing_data() {
        let rows: Vec<jcode_sdk::HistoryMessage> = serde_json::from_value(serde_json::json!([
            {"role":"tool", "content":"", "timestamp_ms":20000,
             "tool":{"id":"a", "name":"bash", "input":{}, "duration_ms":7000}},
            {"role":"tool", "content":"", "timestamp_ms":30000,
             "tool":{"id":"b", "name":"read", "input":{}}}
        ]))
        .unwrap();
        let (items, _) = crate::panel::history_items::build(rows.clone(), Vec::new());
        assert!(matches!(&items[0], Item::Tool { name, .. } if name == "bash"));
        assert!(matches!(&items[1], Item::Tool { name, .. } if name == "read"));
        let times = history_tool_times(&rows);
        assert_eq!(
            times.get("a"),
            Some(&(Some(13000), Some(20000), Some(Duration::from_secs(7))))
        );
        assert_eq!(times.get("b"), Some(&(None, Some(30000), None)));
    }
}

pub(super) fn tool_row_status(
    name: &str,
    done: bool,
    error: Option<&str>,
    output: &str,
    codemode: Option<&CodemodeSummary>,
    receipt_status: Option<crate::tool_icon::Status>,
) -> crate::tool_icon::Status {
    use crate::tool_icon::Status;
    if matches!(
        error,
        Some("Cancelled by user" | "Response stopped before the tool result was received.")
    ) || codemode.is_some_and(|summary| {
        !summary.calls.is_empty()
            && summary
                .calls
                .iter()
                .all(|call| call.status == CodemodeCallStatus::Interrupted)
    }) {
        return Status::Cancelled;
    }
    if error.is_some()
        || (classify::is_codemode(name) && classify::wrapper_failed(codemode, None, output))
    {
        return Status::Failed;
    }
    if name == "bg"
        && let Some(result) = tool_output::background_output(name, output)
    {
        if result.fields.iter().any(|line| {
            matches!(
                line.as_str(),
                "Error: Cancelled by user" | "Status: interrupted" | "Status: superseded"
            )
        }) {
            return Status::Cancelled;
        }
        if result.exit_code.is_some_and(|code| code != 0)
            || result.fields.iter().any(|line| line == "Status: failed")
        {
            return Status::Failed;
        }
    }
    if tool_output::bash_exit_code(name, output).is_some_and(|code| code != 0) {
        return Status::Failed;
    }
    receipt_status.unwrap_or(if done {
        Status::Succeeded
    } else {
        Status::Running
    })
}

pub(super) fn compact_tool_metadata(
    tokens: Option<gpui::AnyElement>,
    clock: Option<gpui::AnyElement>,
) -> Option<gpui::Div> {
    (tokens.is_some() || clock.is_some()).then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .children(tokens)
            .children(clock)
    })
}

/// Keep a block short from the top, noting how much was hidden.
pub(super) fn acknowledge_next(
    pending: &mut VecDeque<usize>,
    accepted: &mut HashMap<usize, Instant>,
    now: Instant,
) {
    if let Some(index) = pending.pop_front() {
        accepted.insert(index, now);
    }
}
