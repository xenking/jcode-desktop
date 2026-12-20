# Agent Instructions

## Git Workflow

- Work directly on `main`. Do not create feature branches or worktrees unless the user asks or isolation is genuinely required, and merge any such branch back into `main` promptly. The automatic release workflow only publishes from `main`, so work left on other branches never ships.
- Always commit and push completed changes to `main`. Do this every time unless the user explicitly asks you not to.
- Commit only the changes you made. Do not include unrelated or pre-existing modifications.
- Use the user's configured Git identity. Never override it with `Jcode`, an invented agent email, `git -c user.*`, or `GIT_AUTHOR_*` / `GIT_COMMITTER_*` values. If identity is missing, resolve the user's established identity rather than inventing one.
- Before committing, verify `git var GIT_AUTHOR_IDENT` and `git var GIT_COMMITTER_IDENT`.
- Enable this repository's identity guard with `git config --local core.hooksPath .githooks`. Do not bypass these hooks. They reject agent identities both at commit time and before pushing, including commits created through plumbing commands.

## Jcode Repository Ownership

- This project also owns and maintains the adjacent Jcode SDK, harness API, and supporting crates in the sibling `../jcode` checkout.
- New desktop functionality usually requires SDK changes. When desktop work requires an SDK, protocol, or shared-runtime change, make the correct change in the Jcode repository directly rather than adding a desktop-only workaround or asking the user to coordinate it.
- Do not change the Jcode TUI unless the task explicitly requires it. Desktop features should normally be delivered through the SDK, not TUI changes.
- Keep cross-repository behavior aligned and commit and push the changes in each affected repository.

## Handterm Repository Ownership

- This project also owns and maintains Handterm at <https://github.com/1jehuang/handterm>, including its reusable `handterm-common` terminal engine.
- Reuse `handterm-common` for terminal emulation rather than copying its code or creating a separate desktop-only engine.
- Fix shared terminal-engine bugs, protocol support, image handling, and core performance issues in the Handterm repository directly. Do not add desktop-only workarounds for shared engine problems or ask the user to coordinate upstream changes.
- Keep GPUI rendering, desktop input and clipboard integration, shortcuts, panel behavior, and hot-reload host integration in Jcode Desktop.
- Pin the Handterm dependency to a specific revision. Test and commit and push Handterm changes before updating Desktop to that revision, then verify the integration and commit and push the Desktop changes separately.

## Visual Design

- Do not add decorative status dots beside text labels or inside status badges. Labels such as Connected, Untested, or Needs attention already convey the state. Use text and subtle color instead of redundant dots.
- Avoid decorative left-hand vertical accent bars or rails to mark or group content cards or sidebar swarm agents; use indentation, spacing, typography, or subtle background fills instead.
- This rule does not prohibit functional scrollbars, pane dividers, complete control outlines, subtle `indent_guides` in file trees, or vertical category indicators in the Context Window breakdown.
- Follow Delta/Zed compact geometry from `jcode-desktop-ui-core::components` rather than mandatory `rounded_full` pills everywhere:
  - `Radius::SM` (4px) for inline badges, keycaps, list rows, and tight toolbar chips.
  - `Radius::MD` (6px) for `Button`, compact square `IconButton`, inputs, and segmented controls.
  - `Radius::LG` (8px) for `Popover`, `ContextMenu`, and floating cards.
- Reserve `Pill` for cases where a pill shape is explicitly desired, keep small inline actions as compact `Button` or `IconButton` controls rather than bare text, and avoid nesting boxes inside boxes.

## Visual release notes

- For a visible Desktop change, identify the `scripts/screenshot.py` offline
  fixture and write a concrete `CHANGELOG.md` bullet. Keep a release text-only
  when two comparable native states cannot show the change.
- After a **public stable** release, follow [Desktop release visuals](docs/release-visuals.md).
  Pin the verified distribution and add `changelog/visuals/vX.Y.Z/<slug>.json`.
  Run `python3 scripts/release_visuals/render.py --validate`, render and `--check`
  both public packages, then review both images before the separate website import.
  Never substitute a build checkout, draft, live session, or a redrawn UI.

## Testing

- For visual inspection, run `python3 scripts/screenshot.py target/ui-review.png`.
  This renders the real app with offline fixture data on a private Xvfb display.
  Use `--no-build` only when the binary is current. Read the resulting PNG with
  the image tool. Do not ask the user for a screenshot before trying this path.

- Test the smallest crate that contains your change, not the UI test binary.
  `jcode-desktop-ui` is a ~130k-line crate, and any `justrust test -p
  jcode-desktop-ui` recompiles it (about 8-10s after a one-line edit, even
  with a test filter). The GPUI-free crates compile in about a second:
  - `crates/jcode-desktop-harness`: harness bridge, remote and managed-cloud
    transports, `remote_targets`, `platform`, `accounts`.
    Run `justrust test -p jcode-desktop-harness`.
  - `crates/jcode-desktop-model`: `diff_model`, `diff`, `learning`, `todoist`,
    `pdf_render`. Run `justrust test -p jcode-desktop-model`.
  - `crates/jcode-desktop-ui-core` (GPUI, ~1.5s): `theme`, `config`,
    `render_stats`, `text_selection`, `prompt_background`, `scrollbar`,
    `image_cache`, `animation_clock`, `transition`, `pulse_text`.
    Run `justrust test -p jcode-desktop-ui-core`.
  - `crates/jcode-desktop-voice` (GPUI): `global_voice_input`,
    `global_voice_overlay`, `global_voice_session`, `tag` (the UI's
    `panel::voice::tag`). Run `justrust test -p jcode-desktop-voice`.
  - `crates/jcode-desktop-accounts-ui` (GPUI): `login_input`, `catalog` and
    `connection` (the UI's `panel::login::{catalog, connection}`).
    Run `justrust test -p jcode-desktop-accounts-ui`.
  - `crates/jcode-desktop-motion`, `crates/jcode-desktop-api`: likewise.
  The UI re-exports these modules at their old `crate::` paths, so find a
  module's home with `ls crates/*/src/<module>.rs`. Run the UI tests only when
  you changed UI code or a crate's public API that UI code uses, and run
  `justrust test --workspace` once before committing.
- Keep new GPUI-free logic in those crates, and keep the UI's view modules
  acyclic: `workspace` may use `panel` and `input`, but non-test code in
  `panel` and `input` must not use `workspace`. Put actions that panels
  dispatch to the workspace in `ui_actions.rs`, not in `workspace.rs`.
- Do not use `niri` for testing or test verification.
- Prefer headless tests that do not open windows, steal focus, move workspaces, or otherwise interfere with the user's active desktop session.
- Use non-`niri` test methods, such as unit tests, integration tests, CLI checks, virtual displays, or isolated test harnesses.

## Rebuild and Reload

- After every significant edit, verify the change, then rebuild and reload the running desktop application so the user immediately receives the updated behavior. Do this throughout the task, not only at the end.
- In a hot-reload desktop session, use the application's **Ctrl+R** rebuild-and-reload action after verification. Treat a successful rebuild and reload as part of completion, not as an optional follow-up. Do not use `selfdev build`, which rebuilds the Jcode CLI rather than Jcode Desktop.
- If rebuilding or reloading fails, diagnose and fix it before reporting the change complete. Do not silently leave the running application on stale code.

## Code comments

Do not add narrative comments, banners, commented-out code or explanations of our own control flow. Use descriptive names, types and tests. Keep license notices, SAFETY and other soundness requirements, tool directives, public API contracts, CLI help and text consumed as data. Preserve non-obvious constraints imposed by external dependencies, platforms or protocols, including relevant issue and RFC links. Leave generated files and vendored code alone.

## Fork notes (xenking/jcode-desktop, keep at end for clean upstream merges)
- The [shared fork ledger](https://github.com/xenking/jcode/blob/master/docs/FORK_LEDGER.md) (`../jcode/docs/FORK_LEDGER.md` locally) records deliberate removals, replacement owners and pending changes. Keep the retired upstream workflows, standalone session search, project dock and in-process Bedrock SDK out of Desktop. `/resume`, project headers and daemon provider routing remain.
- Before publishing an upstream sync, run `../jcode/scripts/check_fork_removals.py desktop . HEAD` on the candidate commit, even after a clean merge. `../jcode/scripts/xk-upstream-sync.sh` enforces this even with `--skip-checks`, including after a late merge from origin.
- Fork-only features: composer prompt autocompletion via jcode-cloud `/v1/completions/prompt`, inline ask card for the agent's `ask` tool, voice backend picker (`[dictation]`, Soniox, SuperWhisper bridge), updater/Sparkle feed pointing at the xenking fork.
- Use `justrust` for Rust checks and tests; run Clippy on affected crates before publishing Rust changes. On macOS, set `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` (for example, `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer justrust check`).
- Depends on the sibling `../jcode` checkout, so jcode edits rebuild Desktop.
- Parallel agents (swarm workers, other sessions) never share a checkout: each works in its own `git worktree` under `~/.jcode/wt/<name>-<repo>` off origin, ships by rebase + fast-forward push to the primary branch, then removes the worktree and branch. This overrides the "Work directly on main" line for parallel work.
- Run [`deslop-please`](https://github.com/deterministic-machines/deslop-please) `--allow .deslop-please.allow` before publishing Rust changes. `.deslop-please.allow` is a burn-down list, not permission: the target is an empty file. New `module-cycle`, `tangle`, `field-leak`, `shallow-module`, `wide-directory` or `long-file` errors fail the check, and code you touch must leave its entries fixed, not kept. Fix them from first principles: decide which layer each module belongs to, why the fields or functions exist and what narrow interface hides them. Fix leaks of one type together, never by mechanical moves that only hide the error. After removing debt, run `--update-allow .deslop-please.allow` so the list only shrinks.
- Before writing, reviewing or refactoring Rust, load the `rust-router` skill and the sub-skill it routes to (`m15-anti-pattern`, `m05-type-driven`, `m09-domain`, `rust-refactor-helper`, `m10-performance`, `m07-concurrency`), plus `rust-skills` for the rule checklist. Swarm worker briefs must say which of these skills to load.
- `python3 scripts/check-fork-egress.py` fails when shipped code gains a `jcode.sh` host literal or a telemetry sender. CI's `python3 -m unittest discover -s tests` and pre-push run it; keep the account API base on `JCODE_API_BASE` and account, pricing and manage links from the configured backend. No Desktop telemetry sender is kept on purpose.
