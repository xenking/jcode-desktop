//! Presentation of background task completions.

pub(in crate::panel) fn copy_summary(summary: &str) -> String {
    summary
        .split('·')
        .map(str::trim)
        .filter(|part| {
            !part.is_empty()
                && *part != "exit n/a"
                && !part
                    .strip_prefix("exit ")
                    .is_some_and(|code| code.parse::<i32>().is_ok())
        })
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" · ")
}

use crate::tool_icon::Status;
use std::time::Duration;

pub(super) fn linked_job(name: &str, input: &str, output: &str) -> Option<String> {
    if name == "bg" {
        let input: serde_json::Value = serde_json::from_str(input).ok()?;
        if !matches!(
            input.get("action")?.as_str()?,
            "wait" | "status" | "output" | "tail"
        ) {
            return None;
        }
        if output.contains("\n---\nTask: ") {
            return None;
        }
        let id = input
            .get("action")
            .and_then(serde_json::Value::as_str)
            .filter(|action| matches!(*action, "wait" | "status"))
            .and_then(|_| output.lines().find_map(|line| line.strip_prefix("Task: ")));
        return id
            .or_else(|| input.get("task_id").and_then(serde_json::Value::as_str))
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
    }
    if name == "bash" {
        let (_, header) = output.split_once("\n\nTask ID: ")?;
        let (id, metadata) = header.split_once('\n')?;
        return (metadata.starts_with("Name: ")
            && metadata.contains("\nStatus file: ")
            && !id.is_empty())
        .then(|| id.to_owned());
    }
    None
}

pub(super) fn seconds(value: &str) -> Option<Duration> {
    let value = value.strip_suffix('s')?.parse().ok()?;
    Duration::try_from_secs_f64(value).ok()
}

pub(super) fn reported_timing(output: &str) -> (Option<i64>, Option<Duration>, bool) {
    let fields = output
        .lines()
        .skip_while(|line| !line.starts_with("Task: "));
    let mut started = None;
    let mut duration = None;
    let mut running = false;
    for line in fields {
        if line == "---" || line.starts_with("Output preview:") {
            break;
        }
        if let Some(value) = line.strip_prefix("Started: ") {
            started = timestamp(value);
        } else if let Some(value) = line.strip_prefix("Duration: ") {
            duration = seconds(value);
        } else if let Some(status) = line.strip_prefix("Status: ") {
            running = status.trim().eq_ignore_ascii_case("running");
        }
    }
    (started, duration, running)
}

pub(super) fn timestamp(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
}

#[test]
fn background_clock_uses_the_job_not_the_tool_latency_or_stdout() {
    let report = "Background task finished.\n\nTask: build-1\nStatus: completed\nStarted: 2026-11-20T13:00:00Z\nDuration: 83.42s\n\nOutput preview:\nDuration: 0.02s";
    let wait = r#"{"action":"wait","task_id":"build-1"}"#;
    assert_eq!(linked_job("bg", wait, report).as_deref(), Some("build-1"));
    assert_eq!(
        reported_timing(report),
        (timestamp("2026-11-20T13:00:00Z"), seconds("83.42s"), false)
    );
    let output = r#"{"action":"output","task_id":"build-1"}"#;
    assert_eq!(
        linked_job("bg", output, "Task: unrelated").as_deref(),
        Some("build-1")
    );
    let bash = "Command started in background as requested.\n\nTask ID: build-1\nName: Build\nOutput file: /tmp/output\nStatus file: /tmp/status";
    assert_eq!(linked_job("bash", "{}", bash).as_deref(), Some("build-1"));
    assert_eq!(linked_job("bash", "{}", "Task ID: unrelated"), None);
}

pub(super) struct Header<'a> {
    pub summary: String,
    pub status: Status,
    pub exit_code: Option<i32>,
    pub duration: Option<&'a str>,
}

pub(super) fn header<'a>(summary: &'a str, done: bool, detail: Option<&str>) -> Header<'a> {
    let mut exit_code = None;
    let mut duration = None;
    let mut status = if done {
        Status::Succeeded
    } else {
        Status::Running
    };
    let mut prose = Vec::new();
    for part in summary
        .split('·')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part {
            "✓ completed" if done => status = Status::Succeeded,
            "✗ failed" if done => status = Status::Failed,
            "↻ superseded" | "interrupted" | "cancelled" if done => status = Status::Cancelled,
            "running" if !done => status = Status::Running,
            "exit n/a" => {}
            _ => {
                if let Some(code) = part
                    .strip_prefix("exit ")
                    .and_then(|n| n.parse::<i32>().ok())
                {
                    exit_code = (code != 0).then_some(code);
                } else if done
                    && part
                        .strip_suffix('s')
                        .is_some_and(|n| n.parse::<f64>().is_ok())
                {
                    duration = Some(part);
                } else {
                    prose.push(part.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
        }
    }
    if status == Status::Failed
        && detail.is_some_and(|text| text.lines().any(|line| line.trim() == "Cancelled by user"))
    {
        status = Status::Cancelled;
    } else if status != Status::Cancelled && exit_code.is_some() {
        status = Status::Failed;
    }
    Header {
        summary: prose.join(" · "),
        status,
        exit_code,
        duration,
    }
}

#[cfg(test)]
#[test]
fn terminal_status_is_not_part_of_the_background_title() {
    let rendered = header("✓ completed · 8.2s · exit 0", true, None);
    assert_eq!(rendered.summary, "");
    assert_eq!(rendered.status.glyph(), "✓");
    assert_eq!(rendered.duration, Some("8.2s"));

    let rendered = header("✗ failed · exit 130", true, Some("Cancelled by user"));
    assert_eq!(rendered.status.glyph(), "⊘");
    assert_eq!(rendered.exit_code, Some(130));

    let rendered = header("35% · Running integration tests", false, None);
    assert_eq!(rendered.status.glyph(), "↻");
    assert_eq!(rendered.summary, "35% · Running integration tests");
}

pub(super) fn detail_text(_task_id: &str, _summary: &str, detail: Option<&str>) -> String {
    let Some(detail) = detail else {
        return String::new();
    };
    if let Some((_, rest)) = detail.split_once("```text\n")
        && let Some((output, _)) = rest.rsplit_once("\n```")
    {
        return super::strip_ansi(output);
    }
    String::new()
}
