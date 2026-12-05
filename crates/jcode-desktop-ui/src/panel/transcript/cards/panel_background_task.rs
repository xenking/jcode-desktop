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
