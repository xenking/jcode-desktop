//! A reading layout for a script stored on one long line.
//!
//! Only the whitespace between tokens is rewritten. Every token, string,
//! template, comment and regular expression keeps its bytes, so the layout
//! maps back to the stored text range by range and copy can use the original.
//! Source this cannot tokenize with certainty is left as it is.
use std::ops::Range;

/// A group is spread over lines when it is longer than this many bytes.
const INLINE_LIMIT: usize = 60;
const MAX_SOURCE: usize = 256 * 1024;
const INDENT: &str = "  ";

/// The laid-out text and, for every rewritten whitespace run, the stored
/// range and the range that replaces it in `text`.
pub struct Reflow {
    pub text: String,
    pub replacements: Vec<(Range<usize>, Range<usize>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Word,
    Open(u8),
    Close(u8),
    Semi,
    Comma,
    LineComment,
    /// Strings, templates, block comments and regular expressions.
    Opaque,
    Operator,
}

struct Token {
    range: Range<usize>,
    kind: Kind,
}

pub fn reflow(source: &str) -> Option<Reflow> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    let tokens = tokenize(source)?;
    let groups = Groups::new(source, &tokens)?;
    layout(source, &tokens, &groups)
}

fn tokenize(source: &str) -> Option<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let kind = match byte {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = bytes[i..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(bytes.len(), |n| i + n);
                Kind::LineComment
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = find(bytes, i + 2, b"*/")? + 2;
                Kind::Opaque
            }
            b'\'' | b'"' => {
                i = skip_string(bytes, i)?;
                Kind::Opaque
            }
            b'`' => {
                i = skip_template(bytes, i)?;
                Kind::Opaque
            }
            b'/' if tokens
                .last()
                .is_some_and(|token| matches!(token.kind, Kind::Close(b')' | b'}'))) =>
            {
                return None;
            }
            b'/' if starts_regex(source, tokens.last()) => {
                i = skip_regex(bytes, i)?;
                Kind::Opaque
            }
            b'(' | b'[' | b'{' => {
                i += 1;
                Kind::Open(byte)
            }
            b')' | b']' | b'}' => {
                i += 1;
                Kind::Close(byte)
            }
            b';' => {
                i += 1;
                Kind::Semi
            }
            b',' => {
                i += 1;
                Kind::Comma
            }
            _ if is_word(byte) => {
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                Kind::Word
            }
            _ => {
                i += 1;
                Kind::Operator
            }
        };
        tokens.push(Token {
            range: start..i,
            kind,
        });
    }
    Some(tokens)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'.' | b'#' | b'@') || byte >= 0x80
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|n| from + n)
}

fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' => return None,
            byte if byte == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn skip_template(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => return Some(i + 1),
            b'$' if bytes.get(i + 1) == Some(&b'{') => i = skip_substitution(bytes, i + 2)?,
            _ => i += 1,
        }
    }
    None
}

fn skip_substitution(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => i = skip_string(bytes, i)?,
            b'`' => i = skip_template(bytes, i)?,
            b'/' => return None,
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// A `/` opens a regular expression where an operand is expected.
fn starts_regex(source: &str, previous: Option<&Token>) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    match previous.kind {
        Kind::Open(_) | Kind::Comma | Kind::Semi | Kind::LineComment => true,
        Kind::Operator => true,
        Kind::Word => matches!(
            &source[previous.range.clone()],
            "return"
                | "typeof"
                | "case"
                | "in"
                | "of"
                | "delete"
                | "void"
                | "throw"
                | "new"
                | "else"
                | "do"
                | "yield"
                | "await"
                | "instanceof"
        ),
        Kind::Close(_) | Kind::Opaque => false,
    }
}

fn skip_regex(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'\n' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// What the layout needs to know about each bracket pair.
struct Groups {
    /// For an opening bracket, whether its contents go on their own lines.
    spread: Vec<bool>,
    /// For an opening bracket, whether its contents are indented.
    indents: Vec<bool>,
    /// For an opening `{`, whether it holds an object rather than statements.
    object: Vec<bool>,
}

impl Groups {
    fn new(source: &str, tokens: &[Token]) -> Option<Self> {
        let count = tokens.len();
        let mut close_of = vec![usize::MAX; count];
        let mut parent = vec![usize::MAX; count];
        let mut semicolon = vec![false; count];
        let mut stack: Vec<usize> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            match token.kind {
                Kind::Open(_) => {
                    parent[index] = stack.last().copied().unwrap_or(usize::MAX);
                    stack.push(index);
                }
                Kind::Close(close) => {
                    let open = stack.pop()?;
                    let Kind::Open(open_byte) = tokens[open].kind else {
                        return None;
                    };
                    if !matches!(
                        (open_byte, close),
                        (b'(', b')') | (b'[', b']') | (b'{', b'}')
                    ) {
                        return None;
                    }
                    close_of[open] = index;
                }
                Kind::Semi => {
                    if let Some(&open) = stack.last() {
                        semicolon[open] = true;
                    }
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return None;
        }
        let newline_after = |index: usize| {
            tokens.get(index + 1).is_some_and(|next| {
                source[tokens[index].range.end..next.range.start].contains('\n')
            })
        };
        let mut spread = vec![false; count];
        let mut indents = vec![false; count];
        let mut object = vec![false; count];
        let mut nested = vec![false; count];
        for index in (0..count).rev() {
            let Kind::Open(byte) = tokens[index].kind else {
                continue;
            };
            let close = close_of[index];
            let nl = newline_after(index);
            if byte == b'{' {
                object[index] = index
                    .checked_sub(1)
                    .is_none_or(|before| opens_object(source, &tokens[before]));
            }
            let length = tokens[close].range.end - tokens[index].range.start;
            let empty = close == index + 1;
            let wants_spread = byte != b'(' && !empty && {
                nl || length > INLINE_LIMIT || (byte == b'{' && semicolon[index]) || nested[index]
            };
            spread[index] = wants_spread;
            indents[index] = wants_spread || (byte == b'(' && nl && !empty);
            if (wants_spread || nested[index]) && parent[index] != usize::MAX {
                nested[parent[index]] = true;
            }
        }
        Some(Self {
            spread,
            indents,
            object,
        })
    }
}

/// Whether a `{` after this token opens an object literal.
fn opens_object(source: &str, before: &Token) -> bool {
    match before.kind {
        Kind::Open(_) | Kind::Comma | Kind::Operator => {
            // `=>` ends an arrow head, so its braces are a body.
            !source[before.range.clone()].starts_with('>')
        }
        Kind::Word => matches!(
            &source[before.range.clone()],
            "return" | "yield" | "await" | "typeof" | "case" | "in" | "of" | "void" | "throw"
        ),
        Kind::Close(_) | Kind::Semi | Kind::LineComment | Kind::Opaque => false,
    }
}

fn layout(source: &str, tokens: &[Token], groups: &Groups) -> Option<Reflow> {
    let first = tokens.first()?;
    let mut text = String::with_capacity(source.len() + source.len() / 4);
    let mut replacements = Vec::new();
    text.push_str(&source[..first.range.start]);
    text.push_str(&source[first.range.clone()]);
    // Open brackets still unclosed, with the index of their opening token.
    let mut open: Vec<usize> = Vec::new();
    let mut indent = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 {
            let previous = &tokens[index - 1];
            let gap = previous.range.end..token.range.start;
            let closing = matches!(token.kind, Kind::Close(_));
            let level = if closing && open.last().is_some_and(|&o| groups.indents[o]) {
                indent - 1
            } else {
                indent
            };
            let original = &source[gap.clone()];
            let newlines = original.matches('\n').count();
            let same_line_comment = token.kind == Kind::LineComment && newlines == 0;
            let wants_break = !same_line_comment
                && (previous.kind == Kind::LineComment
                    || wants_break(source, tokens, groups, &open, index));
            let display: Option<String> = if wants_break || newlines > 0 {
                let lines = newlines.clamp(1, 2);
                let mut gap_text = "\n".repeat(lines);
                gap_text.push_str(&INDENT.repeat(level));
                Some(gap_text)
            } else {
                None
            };
            match display {
                Some(display) if display != original => {
                    let start = text.len();
                    text.push_str(&display);
                    replacements.push((gap, start..text.len()));
                }
                _ => text.push_str(original),
            }
            text.push_str(&source[token.range.clone()]);
        }
        match token.kind {
            Kind::Open(_) => {
                if groups.indents[index] {
                    indent += 1;
                }
                open.push(index);
            }
            Kind::Close(_) => {
                if let Some(opened) = open.pop()
                    && groups.indents[opened]
                {
                    indent -= 1;
                }
            }
            _ => {}
        }
    }
    let last = tokens.last()?;
    text.push_str(&source[last.range.end..]);
    if replacements.is_empty() || !same_tokens(source, &text) {
        return None;
    }
    Some(Reflow { text, replacements })
}

/// Whether a line starts before `tokens[index]` for a reason other than the
/// stored text having one there.
fn wants_break(
    source: &str,
    tokens: &[Token],
    groups: &Groups,
    open: &[usize],
    index: usize,
) -> bool {
    let (previous, token) = (&tokens[index - 1], &tokens[index]);
    let top = open.last().copied();
    match (previous.kind, token.kind) {
        (Kind::Open(_), _) if groups.spread[index - 1] => return true,
        (_, Kind::Close(_)) if top.is_some_and(|o| groups.spread[o]) => return true,
        _ => {}
    }
    match previous.kind {
        Kind::Semi => top.is_none_or(|o| tokens[o].kind == Kind::Open(b'{')),
        Kind::Comma => top.is_some_and(|o| {
            groups.spread[o] && (tokens[o].kind == Kind::Open(b'[') || groups.object[o])
        }),
        Kind::Close(b'}') => {
            let block_level = top.is_none_or(|o| tokens[o].kind == Kind::Open(b'{'));
            let starts_statement = source[token.range.clone()]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '\'' | '"'))
                && !matches!(
                    &source[token.range.clone()],
                    "else" | "catch" | "finally" | "while"
                );
            block_level && starts_statement && closed_group_spread(tokens, groups, index - 1)
        }
        _ => false,
    }
}

/// Whether the group that the `}` at `close` ends was spread over lines.
fn closed_group_spread(tokens: &[Token], groups: &Groups, close: usize) -> bool {
    let mut depth = 0usize;
    for index in (0..=close).rev() {
        match tokens[index].kind {
            Kind::Close(_) => depth += 1,
            Kind::Open(_) => {
                depth -= 1;
                if depth == 0 {
                    return groups.spread[index];
                }
            }
            _ => {}
        }
    }
    false
}

/// Only whitespace may differ between the stored and the laid-out text.
fn same_tokens(source: &str, laid_out: &str) -> bool {
    let bare =
        |text: &str| -> Vec<u8> { text.bytes().filter(|b| !b.is_ascii_whitespace()).collect() };
    bare(source) == bare(laid_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> String {
        reflow(source).map_or_else(|| source.to_owned(), |reflow| reflow.text)
    }

    /// Mapping every stored byte through the replacements must land on the
    /// same character in the laid-out text, outside the rewritten gaps.
    fn assert_maps_back(source: &str) {
        let reflow = reflow(source).expect("source is laid out");
        let (mut at, mut shown) = (0, 0);
        for (stored, display) in &reflow.replacements {
            assert_eq!(
                source[at..stored.start],
                reflow.text[shown..display.start],
                "text between gaps is untouched"
            );
            assert!(source[stored.clone()].trim().is_empty());
            assert!(reflow.text[display.clone()].trim().is_empty());
            (at, shown) = (stored.end, display.end);
        }
        assert_eq!(source[at..], reflow.text[shown..]);
    }

    #[test]
    fn a_one_line_program_gets_statement_breaks() {
        let source = "const a = 1; const b = await tools.todo({}); return b;";
        assert_eq!(
            run(source),
            "const a = 1;\nconst b = await tools.todo({});\nreturn b;"
        );
        assert_maps_back(source);
    }

    #[test]
    fn long_objects_and_arrays_break_after_commas_and_short_ones_stay() {
        let source = "await tools.swarm({ action: 'spawn', label: 'A rather long label for the worker', prompt: 'Check', items: [1, 2] });";
        assert_eq!(
            run(source),
            "await tools.swarm({\n  action: 'spawn',\n  label: 'A rather long label for the worker',\n  prompt: 'Check',\n  items: [1, 2]\n});"
        );
        assert_maps_back(source);
    }

    #[test]
    fn function_bodies_indent_and_else_stays_with_its_brace() {
        let source = "for (const x of xs) { if (x) { a(x); } else { b(x); } } return 1;";
        assert_eq!(
            run(source),
            "for (const x of xs) {\n  if (x) {\n    a(x);\n  } else {\n    b(x);\n  }\n}\nreturn 1;"
        );
        assert_maps_back(source);
    }

    #[test]
    fn strings_templates_comments_and_regexes_keep_their_bytes() {
        let source = "const s = 'a; b, {c}'; const t = `x ${ {a: 1}.a }; y`; const r = /[;,{]\\/;/g; /* ; { */ return s + t;";
        let out = run(source);
        for kept in [
            "'a; b, {c}'",
            "`x ${ {a: 1}.a }; y`",
            "/[;,{]\\/;/g",
            "/* ; { */",
        ] {
            assert!(out.contains(kept), "{kept} in {out}");
        }
        assert!(out.contains(";\nconst t"), "{out}");
        assert_maps_back(source);
    }

    #[test]
    fn for_headers_and_calls_do_not_break_inside_parentheses() {
        let source = "for (let i = 0; i < 3; i++) { f(i, 2); }";
        assert_eq!(run(source), "for (let i = 0; i < 3; i++) {\n  f(i, 2);\n}");
    }

    #[test]
    fn a_line_comment_keeps_its_statement_and_ends_its_line() {
        let source = "a(); // note\nb(); c(); // tail";
        assert_eq!(run(source), "a(); // note\nb();\nc(); // tail");
    }

    #[test]
    fn existing_line_breaks_stay_and_blank_runs_shrink() {
        let source = "a();\n\n\n\nb();\n";
        assert_eq!(run(source), "a();\n\nb();\n");
    }

    #[test]
    fn code_that_cannot_be_read_with_certainty_is_left_alone() {
        for source in [
            "const s = 'unterminated; x",
            "foo({ a: 1;",
            "a); b(",
            "const r = /open;",
            "x = `a ${ b",
        ] {
            assert!(reflow(source).is_none(), "{source}");
        }
        assert!(reflow("run();").is_none());
        assert!(reflow("").is_none());
    }

    #[test]
    fn unicode_text_is_preserved() {
        let source = "const s = 'Έτοιμο 🐪'; log(s);";
        assert_eq!(run(source), "const s = 'Έτοιμο 🐪';\nlog(s);");
        assert_maps_back(source);
    }

    #[test]
    fn regex_after_control_flow_keeps_its_bytes() {
        let source = "if (ok) /a;b/.test(text); next();";
        assert!(run(source).contains("/a;b/"));
    }

    #[test]
    fn regex_in_template_substitution_keeps_nested_templates() {
        let source = "const t = `${ /}/.test(x) ? `a;b` : `c;d` }`; next();";
        let result = run(source);
        assert!(result.contains("`a;b`"));
        assert!(result.contains("`c;d`"));
    }
}
