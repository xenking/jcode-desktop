# Open a swarm worker in another worktree

Run each surface in a fresh private macOS instance so both clicks must open a
worker panel rather than focus one already on screen.

```sh
for surface in sidebar status; do
  run="target/verify-swarm-$surface"
  python3 scripts/verify-jcode-desktop.py launch --run "$run" --fixture swarm-worktree || break
  python3 scripts/verify-jcode-desktop.py drive --run "$run" --journey "swarm-$surface"
  result=$?
  python3 scripts/verify-jcode-desktop.py cleanup --run "$run"
  test "$result" -eq 0 || break
done
```

The fixture creates two checkouts of one repository and assigns the running
worker record to the linked checkout. The journey captures the rendered sidebar
or open status list, clicks the worker through GPUI, and requires exactly one
focused panel for its session ID. The status journey also checks that the list
closes after the click. Inspect the before/after PNGs and JSON in each run.

This exercises GPUI layout, hit testing and production click handlers. It does
not inject operating system mouse events or start a Jcode daemon or a worker.

## Inspect a three-level swarm

Run the same two journeys with `--fixture swarm-nested` and `--journey
swarm-nested-sidebar` or `--journey swarm-nested-status`, each in a fresh run.
The fixture puts a live leaf beneath a finished ancestor and includes a sibling
with no grant. Inspect `swarm-nested-*.png` for indentation and grant text.
The journey checks the roster depths and opens the leaf by clicking its row.
Run the original `swarm-worktree` journeys to check the flat list and its
separate finished section.

## Direct messages in the transcript

Use `launch --fixture swarm-dm --window-width 420 --jcode-bin "$JCODE" --bridge-bin "$BRIDGE"`
with binaries from the sibling checkout, then `drive --journey swarm-dm` and
`cleanup` on the same run. The journey sends a signed multiline DM through its
private daemon, clicks the summary twice, reveals matching text in the body,
and opens the sender's session without changing the recipient's draft.
Inspect `swarm-dm-collapsed.png` for a single elided line,
`swarm-dm-expanded.png` for the Markdown, and `swarm-dm-highlighted.png` for
the matching text. Repeat at a wider width with a fresh run. The notify
delivery path does not write daemon history.
