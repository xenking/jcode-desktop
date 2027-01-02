# Jcode Desktop (xenking fork)

- Verify: `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer justrust test -p <crate>` (smallest affected crate).
- Checks: `python3 -m unittest discover -s tests && python3 scripts/check-fork-egress.py && ../jcode/scripts/check_fork_removals.py desktop . HEAD`.
- Reload running hot-reload app via **Ctrl+R** (not `selfdev build`). No `niri`. Never push to `upstream`.

## Fork notes

See `docs/FORK_LEDGER.md` in the sibling CLI repository.
