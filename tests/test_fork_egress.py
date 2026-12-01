import contextlib
import importlib.util
import io
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "check_fork_egress", ROOT / "scripts" / "check-fork-egress.py"
)
EGRESS = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(EGRESS)


def run(root):
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        status = EGRESS.main(["--root", str(root)])
    return status, output.getvalue()


class ForkEgressTests(unittest.TestCase):
    def tree(self, relative, text):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / "Cargo.toml").write_text('[package]\nname = "jcode-desktop"\n')
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return root

    def test_this_checkout_contacts_no_jcode_sh_host_and_sends_no_telemetry(self):
        status, output = run(ROOT)
        self.assertEqual(status, 0, output)
        self.assertIn("no jcode.sh host and no telemetry sender", output)

    def test_a_hosted_default_fails_with_its_location(self):
        root = self.tree(
            "crates/example/src/lib.rs",
            'const API: &str = "https://api.jcode.sh/v1";\n',
        )
        status, output = run(root)
        self.assertEqual(status, 1)
        self.assertIn("crates/example/src/lib.rs:1: jcode.sh host", output)
        self.assertIn("FAIL:", output)

    def test_a_telemetry_sender_fails_with_its_location(self):
        root = self.tree(
            "crates/example/src/lib.rs",
            'fn report() { jcode_base::telemetry::record_desktop_active("1.0.0") }\n',
        )
        status, output = run(root)
        self.assertEqual(status, 1)
        self.assertIn("crates/example/src/lib.rs:1: telemetry sender", output)

    def test_telemetry_dependency_fails(self):
        root = self.tree("src/main.rs", "fn main() {}\n")
        with (root / "Cargo.toml").open("a") as stream:
            stream.write('posthog = "1"\n')
        status, output = run(root)
        self.assertEqual(status, 1)
        self.assertIn("telemetry dependency: posthog", output)

    def test_docs_tests_and_release_scripts_may_name_upstream(self):
        root = self.tree("docs/release.md", "https://jcode.sh/desktop\n")
        for relative in (
            "tests/test_release.py",
            "scripts/post_discord_release.py",
            "CHANGELOG.md",
        ):
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("https://jcode.sh/desktop\n")
        status, output = run(root)
        self.assertEqual(status, 0, output)


if __name__ == "__main__":
    unittest.main()
