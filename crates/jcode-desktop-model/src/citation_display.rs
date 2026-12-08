//! Hide provider-only citation IDs from assistant prose, not code or link destinations.
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::borrow::Cow;

const OPEN: &str = "\u{e200}cite\u{e202}";
const END: char = '\u{e201}';

pub fn clean(source: &str) -> Cow<'_, str> {
    if !source.contains('\u{e200}') {
        return Cow::Borrowed(source);
    }
    let mut out = String::new();
    let mut copied = 0;
    let mut literal = false;
    for (event, span) in Parser::new(source).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => literal = true,
            Event::End(TagEnd::CodeBlock) => literal = false,
            Event::Text(_) if !literal => {
                let text = &source[span.clone()];
                for (offset, _) in text.match_indices('\u{e200}') {
                    let pos = span.start + offset;
                    if pos < copied {
                        continue;
                    }
                    let word = text[..offset].split_whitespace().next_back().unwrap_or("");
                    if word.starts_with("https://") || word.starts_with("http://") {
                        continue;
                    }
                    let tail = &source[pos..span.end];
                    let end = if let Some(body) = tail.strip_prefix(OPEN) {
                        let n = body.find(END).unwrap_or(body.len());
                        if !body[..n].chars().all(|c| {
                            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '\u{e202}')
                        }) {
                            continue;
                        }
                        if n < body.len() {
                            pos + OPEN.len() + n + END.len_utf8()
                        } else if span.end == source.len() {
                            span.end
                        } else {
                            continue;
                        }
                    } else if span.end == source.len() && OPEN.starts_with(tail) {
                        span.end
                    } else {
                        continue;
                    };
                    out.push_str(&source[copied..pos]);
                    copied = end;
                }
            }
            _ => {}
        }
    }
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MARK: &str = "\u{e200}cite\u{e202}turn523992view0\u{e201}";
    #[test]
    fn hides_only_provider_markup_in_prose() {
        assert_eq!(clean(&format!("Claim.{MARK} Next!")), "Claim. Next!");
        assert_eq!(
            clean("A \u{e200}cite\u{e202}turn1\u{e202}turn2\u{e201}."),
            "A ."
        );
        assert_eq!(clean("A \u{e200}other\u{e201}"), "A \u{e200}other\u{e201}");
        assert_eq!(
            clean(&format!("An unmatched [ in prose. {MARK} End.")),
            "An unmatched [ in prose.  End."
        );
        for (offset, _) in MARK.char_indices().skip(1) {
            assert_eq!(clean(&format!("A {}", &MARK[..offset])), "A ");
        }
    }
    #[test]
    fn preserves_literals_and_real_destinations() {
        let s = format!(
            "inline `{MARK}`, multiline ``start\n{MARK} end``\n\n~~~md\n{MARK}\n~~~\n\n[id]: https://example.com/{MARK}\n\n[Source](https://example.com/a_(b))\nhttps://example.com/{MARK}\n"
        );
        assert_eq!(clean(&s), s);
    }
}
