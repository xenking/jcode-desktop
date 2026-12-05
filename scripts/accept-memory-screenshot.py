#!/usr/bin/env python3
"""Check memory row privacy in a private verify-jcode-desktop.py --fixture memory run."""

import argparse
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", type=Path, required=True)
    args = parser.parse_args()
    verifier = Path(__file__).with_name("verify-jcode-desktop.py")

    def verify(command, *options):
        return json.loads(subprocess.check_output(
            [sys.executable, str(verifier), command, "--run", str(args.run), *options],
            text=True,
        ))

    def drive(action, **params):
        return verify("drive", "--action", action, "--params", json.dumps(params))

    def capture(mode):
        drive("set_composer", text=f"/screenshot-mode {mode}")
        drive("press_key", key="fixture:enter")
        frame = verify("screenshot", "--name", f"memory-mode-{mode}.png")
        return subprocess.check_output(
            ["tesseract", frame["path"], "stdout", "--psm", "11"], text=True,
        ).lower()

    saved = "keep replies concise"
    recalled = ("the build uses mold", "terse replies")
    injected = "the ci build runs on linux"
    normal = capture("off")
    for text in ("recalled 2 memories", "saved (preference)", saved, *recalled, injected):
        if text not in normal:
            raise AssertionError(f"normal frame is missing {text!r}:\n{normal}")

    redacted = capture("on")
    for text in (saved, *recalled, injected, "mem_1", "mem_2", "mem_9"):
        if text in redacted:
            raise AssertionError(f"screenshot mode exposed {text!r}:\n{redacted}")
    if "auto-recalled 1 memory" not in redacted or redacted.count("finished") < 2:
        raise AssertionError(f"redacted frame is missing the two tool rows or memory divider:\n{redacted}")
    print("PASS: normal memory rows render labelled content, screenshot mode hides it")


if __name__ == "__main__":
    main()
