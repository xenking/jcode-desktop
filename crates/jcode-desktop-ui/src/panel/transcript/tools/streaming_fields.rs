//! Read useful top-level fields without waiting for the entire argument object.
//! This is display-only: execution still requires complete, validated arguments.

use serde::de::IgnoredAny;

const PREFERRED: &[&str] = &[
    "intent",
    "command",
    "query",
    "file_path",
    "path",
    "pattern",
    "url",
    "prompt",
    "content",
    "task",
    "action",
];

// Return only decoded string content. An unfinished escape (including either
// half of a surrogate pair) is withheld until it can be decoded atomically.
pub(crate) fn progressive_string(input: &str) -> (String, Option<usize>) {
    debug_assert!(input.starts_with('"'));
    let mut text = String::new();
    let mut offset = 1;
    while offset < input.len() {
        let ch = input[offset..].chars().next().unwrap();
        match ch {
            '"' => return (text, Some(offset + 1)),
            '\\' => {
                let rest = &input[offset..];
                let Some(escape) = rest.as_bytes().get(1) else {
                    break;
                };
                let mut len = if *escape == b'u' { 6 } else { 2 };
                if *escape == b'u' {
                    let Some(hex) = rest.get(2..6) else { break };
                    let Ok(unit) = u16::from_str_radix(hex, 16) else {
                        break;
                    };
                    if (0xD800..=0xDBFF).contains(&unit) {
                        len = 12;
                    }
                }
                let Some(encoded) = rest.get(..len) else {
                    break;
                };
                let Ok(decoded) = serde_json::from_str::<String>(&format!("\"{encoded}\"")) else {
                    break;
                };
                text.push_str(&decoded);
                offset += len;
            }
            ch if ch < ' ' => break,
            ch => {
                text.push(ch);
                offset += ch.len_utf8();
            }
        }
    }
    (text, None)
}

pub(crate) fn summary(input: &str) -> Option<String> {
    let mut rest = input.trim_start().strip_prefix('{')?;
    let mut found: Option<(usize, String)> = None;
    loop {
        rest = rest.trim_start();
        if !rest.starts_with('"') {
            break;
        }
        // Keys must be complete, unlike display values. Never interpret nested
        // fields or punctuation inside a string as top-level summary fields.
        let (key, Some(consumed)) = progressive_string(rest) else {
            break;
        };
        let Some(value) = rest[consumed..].trim_start().strip_prefix(':') else {
            break;
        };
        rest = value.trim_start();
        let rank = PREFERRED.iter().position(|candidate| *candidate == key);
        let (text, consumed) = if rank.is_some() && rest.starts_with('"') {
            let (text, consumed) = progressive_string(rest);
            (Some(text), consumed)
        } else if rank.is_some() {
            let mut values =
                serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
            match values.next() {
                Some(Ok(value)) => (json_scalar(&value), Some(values.byte_offset())),
                _ => break,
            }
        } else {
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<IgnoredAny>();
            match values.next() {
                Some(Ok(_)) => (None, Some(values.byte_offset())),
                _ => break,
            }
        };
        if let (Some(rank), Some(text)) = (rank, text)
            && !text.trim().is_empty()
            && found.as_ref().is_none_or(|(best, _)| rank < *best)
        {
            found = Some((rank, text));
            // Nothing outranks intent. Avoid scanning large trailing bodies.
            if rank == 0 {
                break;
            }
        }
        let Some(consumed) = consumed else { break };
        let Some(next) = rest[consumed..].trim_start().strip_prefix(',') else {
            break;
        };
        rest = next;
    }
    found.map(|(_, text)| text)
}

fn json_scalar(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}
