"""Enforce jcode-desktop repository invariants migrated from AGENTS.md."""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
AGENTS_MAX_BYTES = 3600
CLAUDE_MAX_BYTES = 400
WORKSPACE_IMPORT_RE = re.compile(r"\bcrate::workspace\b|\bsuper::workspace\b")


def strip_test_module(source: str) -> str:
    match = re.search(r"(?m)^\s*#\[cfg\(test\)\]", source)
    return source[: match.start()] if match else source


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
                body = strip_test_module(path.read_text(encoding="utf-8"))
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
