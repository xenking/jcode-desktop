"""Enforce jcode-desktop repository invariants migrated from AGENTS.md."""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
AGENTS_MAX_BYTES = 500
CLAUDE_MAX_BYTES = 400
WORKSPACE_IMPORT_RE = re.compile(r"\bcrate::workspace\b|\bsuper::workspace\b")
CFG_TEST_RE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]")


def _skip_rust_token(source: str, idx: int) -> int:
    n = len(source)
    ch = source[idx]
    if ch == "/" and idx + 1 < n and source[idx + 1] == "/":
        nl = source.find("\n", idx + 2)
        return n if nl == -1 else nl + 1
    if ch == "/" and idx + 1 < n and source[idx + 1] == "*":
        depth = 1
        i = idx + 2
        while i < n and depth > 0:
            if source[i : i + 2] == "/*":
                depth += 1
                i += 2
            elif source[i : i + 2] == "*/":
                depth -= 1
                i += 2
            else:
                i += 1
        return i
    if ch == "r" and idx + 1 < n and source[idx + 1] in ('"', "#"):
        j = idx + 1
        hashes = 0
        while j < n and source[j] == "#":
            hashes += 1
            j += 1
        if j < n and source[j] == '"':
            end_pat = '"' + ("#" * hashes)
            end = source.find(end_pat, j + 1)
            return n if end == -1 else end + len(end_pat)
    if ch == '"':
        i = idx + 1
        while i < n:
            if source[i] == "\\":
                i += 2
            elif source[i] == '"':
                return i + 1
            else:
                i += 1
        return n
    if ch == "'":
        if idx + 1 < n and source[idx + 1] == "\\":
            end = source.find("'", idx + 2)
            return n if end == -1 else end + 1
        if idx + 2 < n and source[idx + 2] == "'":
            return idx + 3
        return idx + 1
    return idx + 1


def _skip_attr_or_ws(source: str, idx: int) -> int:
    n = len(source)
    while idx < n:
        ch = source[idx]
        if ch.isspace():
            idx += 1
        elif ch == "/" and idx + 1 < n and source[idx + 1] in ("/", "*"):
            idx = _skip_rust_token(source, idx)
        elif ch == "#":
            idx += 1
            while idx < n and source[idx].isspace():
                idx += 1
            if idx < n and source[idx] == "[":
                depth = 0
                while idx < n:
                    c = source[idx]
                    if c in ('"', "'", "/", "r"):
                        next_i = _skip_rust_token(source, idx)
                        if next_i != idx + 1:
                            idx = next_i
                            continue
                    if c == "[":
                        depth += 1
                    elif c == "]":
                        depth -= 1
                        if depth == 0:
                            idx += 1
                            break
                    idx += 1
            else:
                break
        else:
            break
    return idx


FIELD_RE = re.compile(r"(?:pub(?:\([^)]*\))?\s+)?(?:r#)?\w+\s*:(?!:)")
MATCH_EXPRESSION_RE = re.compile(r"(?<!\w)if\b|=>")


def _skip_item_after_cfg_test(source: str, idx: int) -> int:
    n = len(source)
    i = _skip_attr_or_ws(source, idx)
    # Distinguish an initializer from a condition (if let) or a match arm.
    field = FIELD_RE.match(source, i)
    declaration = re.match(r"(?:pub(?:\([^)]*\))?\s+)?(?:const|static|type|let)\b", source[i:])
    expression = bool(re.match(r"(?:if|while|for|match)\b", source[i:]))
    delimiters = {"(": ")", "[": "]", "{": "}"}
    angles = 0
    initializer = False
    where_clause = False
    closing = []
    while i < n:
        ch = source[i]
        if ch in ('"', "'", "/", "r"):
            next_i = _skip_rust_token(source, i)
            if next_i != i + 1:
                i = next_i
                continue
        if not closing:
            # A comma can separate fields or type arguments. Never make '<'
            # a required closing pair: constants can compare or shift values.
            # A sibling field still starts after a comparison (x < y),
            # even if the preceding '<' looked like a generic type.
            if ch == "," and angles and field:
                start = _skip_attr_or_ws(source, i + 1)
                if FIELD_RE.match(source, start) or source.startswith("..", start):
                    return i + 1
            if ch == ";" or (ch == "," and not angles and not initializer and not where_clause):
                return i + 1
            if ch in "})":
                return i  # final field without a trailing comma
            if ch == "w" and source.startswith("where", i) and source[i - 1] in " \t\n)>":
                where_clause = i + 5 < n and source[i + 5].isspace()
            # In guards and arm expressions '<' is an operator. Only an
            # explicit turbofish introduces type arguments in that position.
            if not angles and MATCH_EXPRESSION_RE.match(source, i):
                expression = True
            if ch == "=" and declaration and not angles:
                initializer = expression = True
            elif ch == "<" and (angles or not expression or source[:i].rstrip().endswith("::")):
                angles += 1
            elif ch == ">" and angles and source[i - 1] != "-":
                angles -= 1
        if ch in delimiters:
            closing.append(delimiters[ch])
        elif closing and ch == closing[-1]:
            closing.pop()
            if ch == "}" and not closing and not initializer and not angles:
                if expression and re.match(r"else\b", source[_skip_attr_or_ws(source, i + 1):]):
                    i += 1
                    continue
                return i + 1
        i += 1
    return n


def strip_cfg_test_items(source: str) -> str:
    out = []
    pos = 0
    n = len(source)
    while pos < n:
        ch = source[pos]
        if ch in ('"', "'", "/", "r"):
            next_i = _skip_rust_token(source, pos)
            if next_i != pos + 1:
                out.append(source[pos:next_i])
                pos = next_i
                continue
        if ch == "#":
            m = CFG_TEST_RE.match(source, pos)
            if m:
                end = _skip_item_after_cfg_test(source, m.end())
                newlines = source[pos:end].count("\n")
                out.append("\n" * newlines)
                pos = end
                continue
        out.append(ch)
        pos += 1
    return "".join(out)


class RepoInvariantsTest(unittest.TestCase):
    def test_agents_and_claude_byte_budgets(self):
        agents_size = (ROOT / "AGENTS.md").stat().st_size
        claude_size = (ROOT / "CLAUDE.md").stat().st_size
        self.assertLessEqual(
            agents_size,
            AGENTS_MAX_BYTES,
            f"AGENTS.md exceeds {AGENTS_MAX_BYTES} bytes ({agents_size})",
        )
        self.assertLessEqual(
            claude_size,
            CLAUDE_MAX_BYTES,
            f"CLAUDE.md exceeds {CLAUDE_MAX_BYTES} bytes ({claude_size})",
        )

    def test_strip_cfg_test_items_preserves_subsequent_production_code(self):
        sample = (
            "#[cfg(test)]\n"
            "use crate::workspace::TestOnly;\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    use crate::workspace::Hidden;\n"
            "}\n"
            "pub fn prod() { crate::workspace::leak(); }\n"
        )
        stripped = strip_cfg_test_items(sample)
        self.assertNotIn("TestOnly", stripped)
        self.assertNotIn("Hidden", stripped)
        self.assertIn("crate::workspace::leak()", stripped)

    def test_cfg_items_with_array_parameters_and_fields(self):
        source = """
#[cfg(test)] fn probe<T, U>(arg: [u8; 2]) where T: Copy, U: Copy { crate::workspace::hidden(); }
struct Data {
    #[cfg(test)] mock: Result<(u8, u8), [u8; 4]>,
    keep: crate::workspace::Real,
    #[cfg(test)] tail: [u8; 8]
}
"""
        stripped = strip_cfg_test_items(source)
        self.assertNotIn("hidden", stripped)
        self.assertNotIn("mock:", stripped)
        self.assertIn("keep: crate::workspace::Real", stripped)
        self.assertNotIn("tail:", stripped)
        self.assertIn("}", stripped)
        self.assertEqual(stripped.count("\n"), source.count("\n"))

    def test_cfg_statements_preserve_following_calls(self):
        for statement in (
            "if let Some(c) = x {}",
            "while let Some(c) = next() {}",
            "if i < n {}",
            "if a {} else { crate::workspace::hidden(); }",
            "if a {} /* branch */ else if b {} else {}",
            "match x { _ => {} }",
            "Some(x) => {}",
        ):
            source = f"#[cfg(test)] {statement}\ncrate::workspace::leak();"
            with self.subTest(statement=statement):
                self.assertEqual(strip_cfg_test_items(source), "\ncrate::workspace::leak();")

    def test_cfg_guard_and_arm_operators_keep_the_next_arm(self):
        for arm in (
            "Some(x) if x << 1 == 2 => {}",
            "Some(x) if x < 2 => x << 1",
            "Some(x) => x < 2",
            "Some(x) => factory::<A, B>(x)",
        ):
            following = "_ => { crate::workspace::leak(); }"
            source = f"#[cfg(test)] {arm},\n{following}"
            with self.subTest(arm=arm):
                self.assertIn(following, strip_cfg_test_items(source))

    def test_cfg_field_comparison_keeps_the_next_field(self):
        for expr in ("x < 2", "x << 1", "factory::<A, B>(x)"):
            source = f"Data {{ #[cfg(test)] mock: {expr}, keep: crate::workspace::Real }}"
            self.assertEqual(strip_cfg_test_items(source), "Data {  keep: crate::workspace::Real }")

    def test_cfg_field_comparison_keeps_struct_update(self):
        source = "Data { #[cfg(test)] mock: x < 2, ..crate::workspace::base() }"
        self.assertEqual(strip_cfg_test_items(source), "Data {  ..crate::workspace::base() }")

    def test_cfg_const_operators_preserve_following_items(self):
        for expr in ("1 < 2", "1 << 2 == 4", "1 <= 2", "[1 < 2; 2][0]"):
            source = f"#[cfg(test)] const SMALL: bool = {expr};\nfn real() {{ crate::workspace::leak(); }}"
            self.assertEqual(strip_cfg_test_items(source), source[source.index("\n"):])

    def test_ui_panel_and_input_do_not_import_workspace(self):
        ui_src = ROOT / "crates/jcode-desktop-ui/src"
        if not ui_src.is_dir():
            return
        violations = []
        for sub in ("panel", "input"):
            sub_dir = ui_src / sub
            if not sub_dir.is_dir():
                continue
            for path in sorted(sub_dir.rglob("*.rs")):
                if path.name.endswith("_tests.rs") or path.name == "tests.rs":
                    continue
                if "tests" in path.parts:
                    continue
                body = strip_cfg_test_items(path.read_text(encoding="utf-8"))
                for lineno, line in enumerate(body.splitlines(), 1):
                    if line.lstrip().startswith("//"):
                        continue
                    if WORKSPACE_IMPORT_RE.search(line):
                        violations.append(f"{path.relative_to(ROOT)}:{lineno}: {line.strip()}")
        self.assertEqual(
            violations,
            [],
            "panel/input non-test code must not depend on workspace:\n" + "\n".join(violations),
        )


if __name__ == "__main__":
    unittest.main()
