//! Presentation-only cleanup for unresolved provider citation markers.
//!
//! URLs are never inferred from opaque search IDs. Provider-supplied Markdown
//! links pass through unchanged, as do code and Markdown reference destinations.

use std::borrow::Cow;

const START: &str = "\u{e200}cite\u{e202}";
const END: char = '\u{e201}';

pub fn clean(source: &str) -> Cow<'_, str> {
    if !source.contains('\u{e200}') {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    let mut fence: Option<(char, usize)> = None;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let count = trimmed
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .count();
        let first = trimmed.chars().next();
        if let Some((ch, length)) = fence {
            out.push_str(line);
            if first == Some(ch) && trimmed.chars().take_while(|c| *c == ch).count() >= length {
                fence = None;
            }
            continue;
        }
        if count >= 3 && matches!(first, Some('`' | '~')) {
            fence = Some((first.unwrap(), count));
            out.push_str(line);
            continue;
        }
        // Reference definitions and indented code are literal Markdown syntax.
        if line.starts_with("    ")
            || line.starts_with('\t')
            || (trimmed.starts_with('[') && trimmed.contains("]:"))
        {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            if rest.starts_with('`') {
                let n = rest.bytes().take_while(|b| *b == b'`').count();
                let delimiter = "`".repeat(n);
                let end = rest[n..].find(&delimiter).map_or(rest.len(), |i| n + i + n);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            } else if rest.starts_with('[') {
                let end = rest.find(']').map_or(rest.len(), |i| {
                    let next = i + 1;
                    if rest[next..].starts_with('(') {
                        rest[next..].find(')').map_or(rest.len(), |j| next + j + 1)
                    } else if rest[next..].starts_with('[') {
                        rest[next + 1..]
                            .find(']')
                            .map_or(rest.len(), |j| next + j + 2)
                    } else {
                        next
                    }
                });
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            } else if rest.starts_with("http://")
                || rest.starts_with("https://")
                || rest.starts_with('<')
            {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            } else if rest.starts_with(START) {
                if let Some(end) = rest.find(END) {
                    let body = &rest[START.len()..end];
                    if !body.is_empty()
                        && body.chars().all(|c| {
                            c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '\u{e202}'
                        })
                    {
                        rest = &rest[end + END.len_utf8()..];
                        continue;
                    }
                } else if !rest.contains('\n') {
                    // A streaming marker is withheld until it is complete.
                    break;
                }
                out.push('\u{e200}');
                rest = &rest['\u{e200}'.len_utf8()..];
            } else if START.starts_with(rest.trim_end_matches('\n')) && !rest.contains('\n') {
                break;
            } else {
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_unresolved_markers_from_prose() {
        assert_eq!(
            clean("Claim. citeturn523992view0 Next, citeturn1view0turn2search0!"),
            "Claim.  Next, !"
        );
        assert_eq!(clean("A citeturn1"), "A ");
        assert_eq!(clean("A ci"), "A ");
        assert_eq!(clean("A other"), "A other");
    }

    #[test]
    fn preserves_literals_references_and_verified_links() {
        let source = "`citeturn1view0`\n```text\nciteturn1view0\n```\n[id]: https://example.com/citeturn1view0\nhttps://example.com/citeturn1view0\n[Source](https://example.com)";
        assert_eq!(clean(source), source);
    }
}
