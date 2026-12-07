#!/usr/bin/env python3
"""Contract tests for the disclaimed Desktop launcher. Native UI is not exercised."""

import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import desktop_launch


@unittest.skipUnless(desktop_launch.SUPPORTED, "responsibility disclaim is macOS-only")
class DisclaimedLaunchTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.log = (self.root / "child.log").open("w")
        self.addCleanup(self.log.close)
        self.processes = []
        self.addCleanup(self.stop)

    def stop(self):
        for process in self.processes:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)

    def launch(self, argv, **kwargs):
        env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", **kwargs.pop("env", {})}
        process = desktop_launch.launch(argv, env=env, cwd=kwargs.pop("cwd", self.root), log=self.log)
        self.processes.append(process)
        return process

    def test_child_becomes_its_own_responsible_process(self):
        parent_group = desktop_launch.responsible_pid(os.getpid())
        process = self.launch(["/bin/sleep", "30"])
        self.assertNotEqual(process.pid, parent_group)
        self.assertEqual(desktop_launch.responsible_pid(process.pid), process.pid)

    def test_plain_child_stays_in_the_callers_group(self):
        parent_group = desktop_launch.responsible_pid(os.getpid())
        child = subprocess.Popen(["/bin/sleep", "30"])
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)
        self.assertEqual(desktop_launch.responsible_pid(child.pid), parent_group)

    def test_environment_working_directory_and_log_are_applied(self):
        marker = "disclaimed-launch-marker"
        process = self.launch(["/bin/sh", "-c", 'echo "$MARKER"; pwd'],
                              env={"MARKER": marker}, cwd=self.root)
        self.assertEqual(process.wait(timeout=10), 0)
        self.log.close()
        output = (self.root / "child.log").read_text().splitlines()
        self.assertEqual(output, [marker, str(self.root)])

    def test_exit_status_is_reported(self):
        process = self.launch(["/bin/sh", "-c", "exit 3"])
        self.assertEqual(process.wait(timeout=10), 3)
        self.assertEqual(process.returncode, 3)
        self.assertEqual(process.poll(), 3)

    def test_termination_reports_the_signal(self):
        process = self.launch(["/bin/sleep", "30"])
        process.terminate()
        self.assertEqual(process.wait(timeout=10), -signal.SIGTERM)

    def test_wait_times_out_without_killing_the_child(self):
        process = self.launch(["/bin/sleep", "30"])
        with self.assertRaises(subprocess.TimeoutExpired):
            process.wait(timeout=0.2)
        self.assertIsNone(process.poll())

    def test_missing_binary_is_an_error(self):
        with self.assertRaises(OSError):
            self.launch([str(self.root / "missing-binary")])


if __name__ == "__main__":
    unittest.main()
