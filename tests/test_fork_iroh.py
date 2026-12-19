"""Offline contract for building and routing an iroh machine in Desktop."""

from pathlib import Path
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]
HARNESS = ROOT / "crates/jcode-desktop-harness"


class ForkIrohTests(unittest.TestCase):
    def test_default_host_build_and_reload_enable_the_same_iroh_transport(self):
        host = tomllib.loads((ROOT / "Cargo.toml").read_text())
        harness = tomllib.loads((HARNESS / "Cargo.toml").read_text())
        self.assertIn("iroh", host["features"]["default"])
        self.assertIn("jcode-desktop-harness/iroh", host["features"]["iroh"])
        self.assertIn("jcode-sdk/iroh", harness["features"]["iroh"])
        self.assertIn("dep:iroh", harness["features"]["iroh"])
        self.assertTrue(harness["dependencies"]["iroh"]["optional"])

        reload = (ROOT / "src/main.rs").read_text()
        self.assertIn('command.args(ui_feature_args(cfg!(feature = "iroh")))', reload)
        self.assertIn('["--features", "jcode-desktop/iroh"]', reload)

    def test_iroh_machine_keeps_custom_relays_and_recoverable_denial(self):
        remote = (HARNESS / "src/harness/remote.rs").read_text()
        relays = (HARNESS / "src/harness/remote/relays.rs").read_text()
        self.assertIn("relays::config_path()?", remote)
        self.assertIn("connect_iroh_with_relays(peer, options, relays)", remote)
        self.assertIn(".map_err(iroh_connection_hint)", remote)
        self.assertIn("`jcode iroh allow`", remote)
        self.assertIn("relay_urls(config_path)?", relays)


if __name__ == "__main__":
    unittest.main()
