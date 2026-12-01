#!/usr/bin/env python3
"""Fail when Jcode Desktop's shipped code gains a hosted jcode.sh endpoint or a
telemetry sender.

The fork runs on the owner's own infrastructure. Desktop must never contact a
jcode.sh host: the account API base comes from `JCODE_API_BASE`, and account,
pricing and manage links come from the configured backend. This fork also
collects and sends no telemetry, and keeps none of the code that could.

Run from anywhere:

    python3 scripts/check-fork-egress.py            # this checkout
    python3 scripts/check-fork-egress.py --root DIR # a base commit or export

Exit status is 0 when clean and 1 with one line per finding.
"""
import argparse
import re
import subprocess
import sys
from pathlib import Path

# Shipped code only. Docs, tests/ and release tooling may name the upstream
# site; the application binary and its packaging may not.
RUNTIME_GLOBS = (
    "src/**/*",
    "crates/*/src/**/*",
    "applets/**/*",
    "packaging/**/*",
    "build.rs",
    "Cargo.toml",
)
BINARY_SUFFIXES = {".png", ".jpg", ".jpeg", ".gif", ".ico", ".pdf", ".zip", ".dmg"}

FORBIDDEN = (
    (
        "jcode.sh host",
        re.compile(r"(?i)(?:^|[^a-z0-9.-])((?:[a-z0-9-]+\.)*jcode\.sh)(?![a-z0-9-])"),
    ),
    (
        "telemetry sender",
        re.compile(
            r"jcode_base::telemetry"
            r"|jcode_telemetry|jcode-telemetry"
            r"|record_desktop_active|record_desktop_update"
            r"|capture_event|posthog|sentry|segment\.io|amplitude|mixpanel"
        ),
    ),
)

DEPENDENCY = re.compile(
    r"(?m)^\s*(posthog|sentry|sentry-core|segment|amplitude|mixpanel)\s*="
)


def runtime_files(root):
    seen = set()
    for pattern in RUNTIME_GLOBS:
        for path in root.glob(pattern):
            if not path.is_file() or path in seen:
                continue
            if path.suffix.lower() in BINARY_SUFFIXES:
                continue
            seen.add(path)
            yield path


def scan(root):
    findings = []
    count = 0
    for path in sorted(runtime_files(root)):
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        count += 1
        relative = path.relative_to(root)
        for line_number, line in enumerate(text.splitlines(), 1):
            for label, pattern in FORBIDDEN:
                match = pattern.search(line)
                if match:
                    findings.append(f"{relative}:{line_number}: {label}: {match.group(0).strip()}")
        if path.name == "Cargo.toml":
            for line_number, line in enumerate(text.splitlines(), 1):
                match = DEPENDENCY.search(line)
                if match:
                    findings.append(
                        f"{relative}:{line_number}: telemetry dependency: {match.group(1)}"
                    )
    return count, findings


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--test", action="store_true", help="run the guard regression tests")
    mode.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="checkout or export to scan (default: this repository)",
    )
    args = parser.parse_args(argv)
    if args.test:
        suite = args.root / "tests/test_fork_egress.py"
        return subprocess.call([sys.executable, str(suite)])
    root = args.root.resolve()
    if not (root / "Cargo.toml").is_file():
        print(f"not a jcode-desktop checkout: {root}", file=sys.stderr)
        return 2
    count, findings = scan(root)
    if findings:
        for finding in findings:
            print(finding)
        print(
            f"FAIL: {len(findings)} finding(s) in {count} shipped files. "
            "Desktop must not contact jcode.sh or send telemetry; take the "
            "account base from JCODE_API_BASE and links from the backend."
        )
        return 1
    print(f"OK: {count} shipped files, no jcode.sh host and no telemetry sender")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
