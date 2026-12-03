//! A tool approval's arguments as rows a person reads: one row per argument,
//! scalars inline, long text as text with its real line breaks, nested values
//! as indented JSON. Nothing is ever cut; long values fold behind an expand
//! control in the view instead.

use serde_json::Value;

/// Lines a folded value shows before its expand control.
pub const FOLDED_LINES: usize = 6;
/// A one-line string longer than this reads better as a block than inline.
const INLINE_CHARS: usize = 80;
/// Characters a wrapped line holds, for estimating when a value folds.
const LINE_CHARS: usize = 90;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentRow {
    pub key: String,
    pub value: ArgumentValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgumentValue {
    /// A boolean, number, null or short one-line string, shown beside its key.
    Inline(String),
    /// A long or multi-line string, shown under its key.
    Text { text: String, markdown: bool },
    /// An object or array, shown under its key as indented JSON.
    Json(String),
}

impl ArgumentValue {
    /// Whether the view folds this value behind an expand control.
    pub fn folds(&self) -> bool {
        match self {
            Self::Inline(_) => false,
            Self::Text { text, .. } | Self::Json(text) => estimated_lines(text) > FOLDED_LINES,
        }
    }

    /// Lines the value takes unfolded, as the expand control counts them.
    pub fn line_count(&self) -> usize {
        match self {
            Self::Inline(_) => 1,
            Self::Text { text, .. } | Self::Json(text) => text.lines().count().max(1),
        }
    }
}

/// The rows for a call's arguments. An object gives one row per key; any other
/// value is one row named `arguments`. An empty object gives no rows.
pub fn argument_rows(arguments: &Value) -> Vec<ArgumentRow> {
    match arguments {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| ArgumentRow {
                key: key.clone(),
                value: classify(value),
            })
            .collect(),
        Value::Null => Vec::new(),
        other => vec![ArgumentRow {
            key: "arguments".into(),
            value: classify(other),
        }],
    }
}

fn classify(value: &Value) -> ArgumentValue {
    match value {
        Value::String(text) if !text.contains('\n') && text.chars().count() <= INLINE_CHARS => {
            ArgumentValue::Inline(text.clone())
        }
        Value::String(text) => ArgumentValue::Text {
            markdown: looks_like_markdown(text),
            text: text.clone(),
        },
        Value::Array(_) | Value::Object(_) => ArgumentValue::Json(
            serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
        ),
        scalar => ArgumentValue::Inline(scalar.to_string()),
    }
}

fn estimated_lines(text: &str) -> usize {
    text.lines()
        .map(|line| line.chars().count().div_ceil(LINE_CHARS).max(1))
        .sum()
}

/// Whether a string is written as markdown: headings, lists, quotes, fences,
/// links or emphasis at the start of a line or around words.
pub fn looks_like_markdown(text: &str) -> bool {
    let line_marker = text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("# ")
            || line.starts_with("## ")
            || line.starts_with("### ")
            || line.starts_with("- ")
            || line.starts_with("* ")
            || line.starts_with("> ")
            || line.starts_with("```")
            || line
                .split_once(". ")
                .is_some_and(|(number, _)| number.parse::<u32>().is_ok())
    });
    line_marker || text.contains("](") || text.contains("**") || text.contains('`')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scalars_sit_inline_and_long_text_keeps_its_line_breaks() {
        let text = "## Итоги\n\n- первый пункт\n- [ссылка](https://example.com)\n";
        let rows =
            argument_rows(&json!({"dryRun": true, "ref": "@vlad", "count": 3, "text": text}));
        let row = |key: &str| {
            rows.iter()
                .find(|row| row.key == key)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(row("dryRun"), ArgumentValue::Inline("true".into()));
        assert_eq!(row("count"), ArgumentValue::Inline("3".into()));
        assert_eq!(row("ref"), ArgumentValue::Inline("@vlad".into()));
        assert_eq!(
            row("text"),
            ArgumentValue::Text {
                text: text.into(),
                markdown: true
            }
        );
    }

    #[test]
    fn a_long_value_folds_but_is_never_cut() {
        let text = "line\n".repeat(400);
        let rows = argument_rows(&json!({"text": text}));
        let value = &rows[0].value;
        assert!(value.folds());
        assert_eq!(value.line_count(), 400);
        assert!(
            matches!(value, ArgumentValue::Text { text: shown, markdown: false } if *shown == text)
        );
        let short = argument_rows(&json!({"text": "one\ntwo"}));
        assert!(!short[0].value.folds());
    }

    #[test]
    fn nested_values_are_indented_json_and_odd_shapes_still_show() {
        let rows = argument_rows(&json!({"to": ["a", "b"]}));
        assert_eq!(
            rows[0].value,
            ArgumentValue::Json("[\n  \"a\",\n  \"b\"\n]".into())
        );
        assert!(argument_rows(&json!({})).is_empty());
        assert!(argument_rows(&Value::Null).is_empty());
        assert_eq!(argument_rows(&json!(7))[0].key, "arguments");
    }

    #[test]
    fn plain_prose_is_not_mistaken_for_markdown() {
        assert!(!looks_like_markdown(
            "Hello there.\nSee you tomorrow at 10."
        ));
        assert!(looks_like_markdown("1. first\n2. second"));
        assert!(looks_like_markdown("run `cargo test` first"));
    }
}
