# Jcode Desktop (xenking fork)

- Sibling `../jcode` owns the SDK, harness API, and shared crates; Handterm owns `handterm-common`. Make shared fixes there rather than desktop-only workarounds.
- Verify the smallest affected crate with `justrust` (on macOS set `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`); run `justrust test --workspace` once before committing.
- Do not use `niri` for testing. Use headless checks or `python3 scripts/screenshot.py target/ui-review.png`.
- After verified edits in a hot-reload session, rebuild/reload via **Ctrl+R** (do not use `selfdev build`).
- UI layering (`panel`/`input` must not use `workspace`) and byte budgets are enforced by `tests/test_repo_invariants.py`.
- Egress and telemetry bans (`jcode.sh` literals) are enforced by `scripts/check-fork-egress.py`.
- Visual design: avoid decorative status dots beside labels and decorative left-hand vertical accent bars; use `Radius::SM`/`MD`/`LG` from `jcode-desktop-ui-core::components`.
- Before pushing: run `python3 -m unittest discover -s tests`, `../jcode/scripts/check_fork_removals.py desktop . HEAD`, and `deslop-please --allow .deslop-please.allow`.
- Parallel agents use separate `git worktree`s under `~/.jcode/wt/<name>-<repo>`; keep Git identity as configured; never push to `upstream`.
- No narrative comments, banners, or commented-out code.
