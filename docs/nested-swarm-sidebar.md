# Nested swarm sidebar

Root sessions remain ordinary sidebar entries. Sessions with swarm ownership metadata are rendered inside their root's entry rather than duplicated as top-level history entries. Ordinary transcript forks do not imply swarm ownership.

## Visibility

The sidebar is window-scoped: it lists the sessions this window has open and the sessions another client reports as user-attached. A swarm is not window state. The TUI shows a coordinator's workers inside the coordinator's session, and those workers keep running while nobody has the coordinator open anywhere, so a window-scoped filter on its own hides live work: the coordinator (driven from the TUI, from another window, or headless) disappears and takes every worker under it with it.

A coordinator that owns at least one live worker (running, queued or blocked) is therefore always a row, in the Live section, whichever client drives it and whichever window opened it. Its workers nest under it exactly as they do for an opened coordinator, and a live worker whose coordinator has left the catalog stays visible on its own. A swarm whose workers have all finished is history like any other session: it appears only when this window opened it, a client is attached to it, or the user closed it here.

A worker sits under its direct parent. Sorting moves sibling branches without separating a worker from its descendants. Clicking a row opens or focuses that worker's conversation. Every row is one line: grants do not add a line under a coordinator or a worker. Hover over a worker for its modes, profile, tool restrictions and limits. A coordinator's grant editor sits in the row's right-click menu while the session can still edit it; right-clicking a worker row opens its editor directly.

## Status glyphs

Each worker row shows one SVG glyph for the latest persisted state, in the same vocabulary the CLI uses:

| Glyph | State |
| --- | --- |
| spinner (spins, 900ms) | running |
| check | ready / done |
| cross | failed |
| pause | blocked / waiting |

The spinner is its own leaf view ticking at 20Hz on the shared decorative grid, so a live worker stays visibly live without rebuilding the sidebar, header or rows around it. Non-running glyphs are plain still icons. `reduce_motion` (system or appearance setting) stops both the spin and the breathing pulses.

## Folding

The sidebar shows live workers, their ancestors, and the latest three recently finished workers. The rest fold into `+N finished` under the block.

## Composer bar

The pill in the composer's meta row shows the live worker count. Click it to open the roster. A nested roster keeps descendants under their parent, including finished ancestors of live workers. The flat roster keeps its separate section for finished workers. Each row opens that worker's chat. The composer also shows the agent activity icon:

| Icon | Meaning |
| --- | --- |
| idle dot | no turn running, no live worker |
| thinking | a turn is running |
| tool | the running turn is executing a tool |
| hourglass | this agent is idle but owns a live worker |

Both are leaf views, so their animation never rebuilds the composer, and both carry a tooltip naming the state.

## Transcript cards

Inline `swarm` calls retain their original targets and tool output. Use the sidebar or composer roster for the live tree.

## Data

The SDK session API exposes optional `parent_session_id`, `agent_label`, `swarm_status`, and `spawn_grant`. The parent is the worker's spawner, not the transcript's fork parent. Remote parent IDs are namespaced to the same host as the child. Live status events update the roster without waiting for a session poll. Status is the last reported state, not an independent liveness probe.

## Verification

Current regression commands:

```sh
cargo test -p jcode-desktop-ui --lib swarm
python3 scripts/screenshot.py target/swarm-review.png --swarm
python3 scripts/screenshot.py target/swarm-native.png --swarm-interact --no-build
```

Use `--no-build` only after a current paired Desktop build. Native acceptance drives the real UI on private Xvfb: OCR checks the three worker rows are nested and indented under their coordinator with no text strip or expansion controls, and native clicks check that a worker row opens that worker's chat while the lead row keeps its own panel. Per-step PNGs and a `.swarm.json` report accompany the capture.

`JCODE_DESKTOP_SCREENSHOT_SWARM=real` renders the user's own coordinator and workers from trimmed copies of real `~/.jcode` session files (`crates/jcode-desktop-harness/src/fixtures/microbe_home` plus `usage_home`), so a review capture shows real data shapes instead of invented ones. `JCODE_DESKTOP_SCREENSHOT_SWARM=1` still renders the small three-agent fixture the native acceptance uses.

GPUI tests cover exact nesting geometry, all four status glyphs, the fold count, the composer pill's presence and absence, the activity icon's four states, and every entry point that opens a worker (sidebar row, composer list row, transcript card).

A nested spawn that exceeds the root's default depth asks the owner first, and a
worker's own question reaches the root as a card labelled with the worker. Both
are checked end to end against a private daemon:

```sh
python3 scripts/accept-descendant-ask.py --desktop target/verify-build/debug/jcode-desktop \
  --jcode ../jcode/target/verify-jcode/selfdev/jcode --evidence target/verify-descendant-ask
```

The script approves the depth card, answers the worker's question with the keys
a person presses, and requires the worker's next request to contain the answer.

The session catalog remains bounded. A child whose parent is outside the loaded catalog stays visible independently until its parent is available.
