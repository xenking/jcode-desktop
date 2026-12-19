"""The shared task view must return the same GPUI types Desktop uses."""

from pathlib import Path
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]


class ForkGpuiTests(unittest.TestCase):
    def test_shared_components_resolve_the_desktop_gpui(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        host = manifest["workspace"]["dependencies"]["gpui"]
        patch = manifest["patch"]["crates-io"]["gpui"]
        self.assertEqual(host["git"], "https://github.com/xenking/gpui")
        self.assertEqual((patch["git"], patch["rev"]), (host["git"], host["rev"]))

        packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
        gpui = [package for package in packages if package["name"] == "gpui"]
        self.assertEqual(
            [(package["version"], package["source"]) for package in gpui],
            [("0.3.0", f"git+{host['git']}?rev={host['rev']}#{host['rev']}")],
        )

        def gpui_dependency(name):
            package = next(package for package in packages if package["name"] == name)
            matches = [dep for dep in package["dependencies"] if dep.split()[0] == "gpui"]
            self.assertEqual(len(matches), 1, name)
            return matches[0]

        self.assertEqual(gpui_dependency("jcode-gpui-components"), gpui_dependency("jcode-desktop"))
        self.assertEqual(gpui_dependency("jcode-desktop-ui"), gpui_dependency("jcode-desktop"))


if __name__ == "__main__":
    unittest.main()
