# Official GPUI and a browser client for remote machines

Native Desktop pins GPUI 0.3.0 on `xenking/gpui:desktop-official` at `ead6565cdae885e9b3e851db1e6ae262527a6bee`. The standalone browser client pins its descendant `d625150b63e6e3be92934c9c5bc490f8871bd215`. The two web-only commits synchronize the browser input context after application edits and focus changes. They do not change the native ABI. The full workspace still pulls native network and process code into its Wasm build. Browser upgrades use tickets instead of the native Bearer header.

The target is a browser-only client, without a local helper. Share Desktop's views and the existing Harness protocol. Run transcription on the server. Use shortcuts while the document has focus. Treat a shell running on the selected machine as remote, not as a shell on the browser's computer. A browser tab cannot reproduce the native app's system-wide shortcuts, native background overlay, or direct access to local PTYs. The isolated Chrome transport check can pair, connect and open a daemon session. Chrome can open a listed session, page through its history, send text, read a streaming reply, stop a turn and restore a draft after switching away. This is a partial remote client, not the full native workspace.

## Open locally

After a paired macOS install, run `jcode web` on the daemon machine. It opens the system browser. You do not have to run a web server, build anything or copy a device token. If the browser gateway is off, the command prints the settings rather than changing them.

Set these values in the existing `[gateway]` section of `~/.jcode/config.toml` once and restart the daemon after saving. If you use another port, match it in both places. Use a literal loopback IP, not a public interface.

```toml
[gateway]
enabled = true
harness_enabled = true
bind_addr = "127.0.0.1"
port = 7643
harness_browser_origin = "http://127.0.0.1:7643"
```

The page has the authority of a paired Harness device. The CLI checks the active gateway first. It opens a URL with a single-use, five-minute Harness invitation in the fragment, not in the request path or query string. The page removes the fragment, exchanges the invitation locally and keeps the device credential in memory. Do not share the launch URL. Starting again pairs the same `local-desktop-web` device and disconnects its old tab. To revoke it, use `jcode pair --revoke local-desktop-web`. Closing or reloading the page loses unsent drafts.

The paired macOS packager stages release Wasm and its runtime files under `Jcode.app/Contents/Resources/web` before signing. The gateway serves only approved assets for the configured origin. A standalone installation can instead place the same clean `web/` bundle next to its daemon binary. Never point it at a directory of untrusted code.

## Optional remote terminal

Terminals are **off by default**. On a Unix daemon, set `harness_browser_terminal = true` in the existing `[gateway]` section only if every paired Harness browser using the trusted origin may open a shell as the daemon user. Restart the daemon after changing this setting. The shell starts in the attached session's directory. **That directory is not a sandbox.** The shell can access whatever the daemon user can access. This is not a read-only preview or an agent tool. No CLI switch or browser request can grant this permission.

The button appears only when the gateway advertises `browser_terminal_v1` to an authenticated browser ticket. Native Bearer, phone, stdio and ordinary IPC clients do not receive it. Each browser connection gets at most one PTY, with eight slots across the daemon. The server accepts 2–400 columns and 2–160 rows, 4096 bytes per input and 16 KiB per read. The client stops polling on close. A 120-second gap between terminal operations expires the PTY. Closing the pane, changing sessions, dropping the socket or revoking the device ends the terminal. Reconnection does not recreate it or resend input. Detached processes are not a supported lifecycle guarantee.

## Browser dictation

Select **Dictate** next to Send, allow the microphone and choose **Finish recording**. The tab sends a mono 16 kHz WAV to the selected daemon’s configured dictation provider. Its transcript is inserted at the caret and stays editable. It does not send a prompt. **Cancel** before finishing discards the clip without uploading. Switching sessions or losing the socket discards the pending result. Cancelling after an upload cannot retract audio already sent. Hiding the tab cancels a recording. The five-minute recording limit stays below the server’s 10 MiB limit.

The control requires a secure context, microphone and media APIs and `transcribe_v1`. Configure a backend that accepts uploaded recordings on the daemon. Provider keys are not entered in the browser. The external command backend does not support uploads. This is not live partial transcription or a global keyboard shortcut.

## Native acceptance

Desktop `8acfac75` with jcode `b92e62b38` passed the full macOS workspace tests, Clippy, a source build and the private tools, composer and search journeys. Search needs the `resume-preview` fixture. Host transaction tests cover activation, rollback and ABI rejection with test roots, not a running user's replacement library. Restart the native host to change the GPUI fingerprint. Do not hot-load this UI into an older host.

The first port failed nine redraw checks. Rebuilding the workspace, sidebar and full transcript for every animation tick or text delta is a user-visible cost. GPUI commits `df3ee5d1` and `ead6565c` carry dependency tracking, rendering around changed child views and reuse of official Taffy nodes. Desktop opts in with `desktop-retention`. The browser does not. Upstream GPUI's text system, platform backends, curve renderer and layout engine remain in use. See `crates/gpui/src/fast` in the patch branch and `workspace/remotes/panel_cache_tests.rs` here.

The orb fork at `e1db851` supplies geometry without pulling GPUI 0.2 into the graph. The spike now uses the official macros, not the old overlay. Desktop uses `test-support` for native control. The manual navigation profile reports instrumented view renders instead of the removed fork's internal layout counters. GPUI also exposes synchronous host window creation, an arena bridge and placement of cached curves.

The macOS run does not cover Linux early presentation or graphics startup, X11 or Wayland input, FreeBSD, Windows or mobile. The previous fork's Linux startup environment variables have no implementation in the current backend. Do not treat those optimizations as ported or claim performance parity.

## Source baseline

The investigation used Desktop `2941de02b195bdd6765157170a233fc8414ce3db` and jcode `5b43790f44a35823bd8376e1e33917301eedaa60`. Paths below are relative to Desktop unless marked `jcode` or `GPUI`. See the [decision log](gpui-decisions.tsv).

[Official GPUI](https://github.com/zed-industries/gpui/tree/1ae15b07321a7e78673853d4676ebf3e8fe1243e) is a standalone Apache-2.0 workspace. Keep the separate bundled font and asset licenses. Its only tag at inspection was `v0.3.0` at `531fd5df` on 2026-12-09. `RELEASING.md` describes coordinated publishes via Zed Actions, not a fixed schedule or a release for every merge. Pin a commit. Do not follow the Zed monorepo's moving branch.

`gpui_platform` selects `gpui_platform_web`. Its `src/platform.rs` tries WebGPU and can retry on a fresh WebGL2 canvas. Start with `default-features = false` on the web platform dependency. The default `multithreaded` option needs nightly and a cross-origin-isolated page. Adding workers changes scheduling, not the browser sandbox. The platform starts with an empty font database. Test mixed scripts and line wrapping, including [upstream issue 474](https://github.com/zed-industries/gpui/issues/474).

### What to carry

The pinned tree and official GPUI have **no Git merge base**. The fork's `UPSTREAM` records an extraction of Zed `7960b2a7c9568e90fbe0727332149e5b2a5fd57a` at `11a44c4882f32789a8292b3f0682ffa4e6b6e79e`. The [inventory](gpui-patches.tsv) contains the import and every later commit reachable from `2257af1a`, including one merge. The spike and vendored macro pin `be875c56` is an ancestor. Stable patch IDs for the 123 non-merge changes have no exact match in official history. That does not rule out equivalent behavior.

Run in a clone of official GPUI to check the comparison. Set `inventory` to the absolute path of `docs/gpui-patches.tsv`.

```sh
git fetch https://github.com/xenking/gpui 2257af1a5628de64ff3ce385139aeb23e330bf74
old=2257af1a5628de64ff3ce385139aeb23e330bf74
up=1ae15b07321a7e78673853d4676ebf3e8fe1243e
git merge-base "$up" "$old"  # Expect exit 1 and no output.
git merge-base --is-ancestor be875c56343dcbd45127a9805781a9e128057dd7 "$old"
git log --reverse --topo-order --format='%H%x09%s' "$old" | diff - <(tail -n +2 "$inventory" | cut -f1,3)
patch_ids() { git log --no-merges --no-renames -p "$1" | git patch-id --stable | sort; }
join <(patch_ids 11a44c48.."$old") <(patch_ids "$up")
```

The dispositions below describe a porting decision, not a runtime test result. The `desktop-official` branch in `xenking/gpui` follows the official tree. Commit `4e2e9d90` connects the previous fork as a second parent without importing its source. Check this with `git diff --exit-code 4e2e9d90^1 4e2e9d90`. Compare the candidate against `1ae15b07` by tree, not by counting commits reachable through both parents.

| Inventory label | Action and evidence |
| --- | --- |
| `baseline` | Use the official workspace rather than the old extraction. |
| `carry` | Split `d66d89a5` into three behaviors. `crates/jcode-desktop-api/src/lib.rs` passes `ElementArenaContext` across host and UI copies. Upstream `window.rs` has private thread-local arenas, not that API. Preserve the active app arena across reload and rollback. In `elements/list.rs`, preserve lazy size hints on width changes and include padding in `max_scroll_offset` (`d7896e1a`). Upstream clears hints and omits this padding. Linux Wayland and X11 still need the pinch translation delivered as scroll after zoom. Check `media/inline_image.rs` and the canvas with combined input. |
| `upstream` | Use official `dcc5e142` for queue availability including FreeBSD and `fd49cbf2` for external drops after typing. Verify the FreeBSD build and `test_external_file_drop_after_key_down` before retirement. |
| `adapt` | Official GPUI has `test-support`, not `test-api` (`1cfbc5d3`). Check production native control, debug bounds and the macOS headless renderer. Avoid pulling the test runtime into Wasm. |
| `linux` | `src/host/startup_policy.rs` sets early presentation, background fonts and Vulkan preferences. Upstream lacks these switches. Port the startup behavior with the Wayland deadlock fix as a unit unless cold-start checks show it is redundant. |
| `check` | Test the IME callback unwind boundary (`b3528453`), frame and asset requests outside render, touch gestures and Wayland axis stops. Carry missing behavior only. Source inspection alone cannot establish equivalence. |
| `retained` | The fork caches layout, paint and input dependencies. Compare redraws, scrolling, hit tests, debug bounds and text input on real transcripts before deciding which optimizations to port. Do not copy the entire `fast` tree. |
| `measure` | Compare native startup, tab traversal, text, GPU and frame behavior against the baseline. These changes are not a prerequisite for selecting the web backend. |
| `tooling`, `mobile` | Do not import fork-specific reports, instrumentation, reorganizations or Android and iOS backends for Desktop. Check shared text input types when compiling. |

One more dependency blocked a direct substitution. `gpui-thinking-orbs` at `8bb92031` requests `gpui = "0.2.2"`. The official `0.3.0` cannot satisfy that range via `[patch.crates-io]`. The orb fork isolates its drawing data via `default-features = false`. Check `cargo tree -d`, both manifests outside the workspace and their locks. Keep `GPUI_REVISION`, the host, and the UI library on one identical revision and feature set. A changed host ABI needs a safe restart, not a hot reload into the old host.

## Remote access

`crates/jcode-desktop-harness/src/harness/remote/transport.rs` dispatches by target. SSH uses the SDK's OpenSSH transport to `jcode api --stdio`. Managed cloud provisions a target and uses SSH. A paired machine uses `JcodeClient::connect_paired_harness`. `harness/machine_link.rs` opens a separate, capability-checked state link on demand. Failure of state sync does not invalidate the session. Keep machine IDs on sessions, snapshots and requests. Do not route a failed request to another machine.

In jcode, `crates/jcode-sdk/src/paired_harness.rs` checks `/health` for `harness_v1`, posts a scoped pairing code and device identity to `/pair`, then opens `/harness/v1` with a Bearer header. It can negotiate multiplexing. Without multiplexing, each text message carries one Harness frame. `crates/jcode-base/src/gateway.rs` requires the header, rejects query strings and distinguishes the phone scope on `/ws`. The [browser WebSocket constructor](https://websockets.spec.whatwg.org/#the-websocket-interface) exposes URL and protocols, not arbitrary headers.

The gateway now supports single-use tickets for browser upgrades. Keep the native path and message schema intact. Exchange a valid Harness device credential over HTTPS for a short-lived random ticket. Bind it to the allowed page origin and device. Consume it once, atomically, before accepting a browser socket. Recheck revocation. Keep credentials out of URLs, persistent browser storage, telemetry and logs. Require the browser origin to be explicitly trusted. The gateway must be opt-in and fail closed. Do not broaden wildcard CORS or turn a phone token into Harness access. Hosting beyond isolated loopback needs separate approval.

### Browser transport check

Run `python3 scripts/verify-browser-harness.py /path/to/jcode` with the dedicated Chrome-Agent profile available on port 9333. The script starts a private daemon with its own home, loopback gateway and socket. It opens a test tab on the gateway's own origin. It does not open a remote listener or make a model request.

On jcode `1a3d25646` the browser paired, the direct upgrade was denied and the ticket request returned 404. On `2de54425c` the ticket returned 200, the first upgrade worked, a replay failed and the client received `hello_ok`, `pong` and `attached` for a new session. This checks the wire protocol, not an external TLS proxy, the GPUI renderer or persistence. For the deployment boundary see `docs/PAIRED_BROWSER.md` in jcode.

### Run the GPUI conversation check

The standalone `web` package reuses the Machines panel's `workspace/remotes/machine_sessions.rs`, the native `prompt_background.rs` renderer and the model's `text/field.rs` selection and UTF-16 helpers. Its transcript and composer hosts are browser-specific GPUI views. They do not import the desktop provider runtime or the entire native panel. For a source check, install the `wasm32-unknown-unknown` target. On Apple Silicon the builder fetches and verifies the pinned wasm-bindgen archive if needed. Other platforms require matching wasm-bindgen on PATH. Start the dedicated Chrome-Agent profile on port 9333. From the repository root run:

```sh
node --test web/*.test.mjs
stage=$(mktemp -d)
cp /path/to/new/jcode "$stage/jcode"
python3 scripts/build-browser.py --install "$stage/web"
mkdir "$stage/shots"
python3 scripts/verify-browser-harness.py "$stage/jcode" --catalog "$stage/shots/catalog.png" --scrollback
```

The last test turn asks for a sample colour using the daemon's real `ask` tool. Compare `ask.png`, `ask-selected.png` and `ask-complete.png`. No answer is preselected. The check must select Orange, explicitly submit and receive that selection in the tool response. The transport tests also reject stale revisions, unknown kinds and approvals rather than interpreting them as ordinary questions.

The private daemon stores a no-reply message in `Browser session proof`. With `--scrollback`, it first stores 128 older prompts. The test invokes `jcode web --browser` with a test opener that passes the launch URL to a blank Chrome-Agent tab. The tab must load the bundled page directly from the real loopback gateway. There is no HTML substitution or second asset server. Only the model is a local SSE fixture. No external provider or TLS proxy participates.

To test the opt-in, run the same command with `--terminal` and omit `--scrollback`. The test checks resize and input, captures `terminal.png`, then verifies the shell PID is gone after explicit close and re-pairing. Run with just `--terminal` and no catalog to check the disconnect path. The default invocation checks that the gateway refuses terminal access.

For dictation, run `uv run --no-project --with websockets==15.0.1 python scripts/verify-browser-harness.py "$stage/jcode" --catalog "$stage/shots/catalog.png" --voice`. This substitutes a generated tone for the microphone and a loopback WebSocket service for Soniox. Chrome still captures and converts the audio, the real daemon validates and forwards it, and the provider fixture checks that it received one nonempty PCM stream. Compare `voice-denied.png`, `voice-recording.png` and `voice-transcript.png`. This checks the integration, not a physical microphone or provider accuracy.

Inspect the PNGs next to the catalog capture. `history.png` shows the selected session. `earlier.png` must show `First message · 你好 · Привет · 🍋` after loading the older page. `reply.png` shows the sent prompt, a `read` tool card and `Private stream complete`. `tool.png` shows the expanded arguments and the remote file contents. The fixture only supplies the model request. The daemon must actually open `browser-proof.txt` and return its contents to the fixture. `reopen.png` shows that reply plus an unsent `Next message` after switching back. `stop.png` shows the second answer interrupted at `Private stream`. `disconnect.png` must still show `Unsent draft` after the private daemon exits. `restored.png` shows the same unsent text after the gateway restarts. `resumed.png` shows the response after an explicit Enter. The provider fixture verifies that each submitted prompt is present exactly once in the resumed turn. Re-pairing the isolated device must then stop retries with `Access denied`. It does not infer rendered text from WebSocket events.

The GPUI workspace groups up to 100 sessions by their remote working directory. Use the project’s + button for a session in that directory or New session for the daemon’s default location. A fresh socket avoids reusing the previous session when creating another one. Refresh reloads the list without replacing the current composer. Switching away stores the draft under its session ID. The browser test captures the new session in `workspace.png` and switches twice to verify draft isolation. Enter sends and Shift+Enter inserts a newline. Drafts stay in tab memory only. The client requests `bounded_history_v1` pages when available, finishing split UTF-8 rows before displaying them. A dropped connection does not replay an unacknowledged prompt. Reloading discards drafts. Tool cards show partial arguments, execution status, output and failures. Click a header to expand or collapse the arguments and output. Calls are matched by ID, including chunked results. The native and web views both use `panel/transcript/tools/streaming_fields.rs` for progressive titles. Concurrent changes between attach and the history snapshot can duplicate rows. A shared replay cursor or snapshot watermark remains to be verified before claiming multi-client parity.

With a persisted session open, choose Files, select a directory and open a text file. Up goes to the parent. Chat returns to the transcript. The remote daemon resolves relative paths under the session directory. The browser cannot pass a local file handle to the daemon. The test project is separate from the private home and runtime data. Inspect `files.png`, `folder.png`, `preview.png` and `binary.png` for the tree, nested README and binary denial.

For a trusted HTTPS proxy, follow the gateway requirements in jcode's `docs/PAIRED_BROWSER.md`. The remote page needs an existing paired device token. It has full Harness authority. Use only a trusted page and device. The page keeps the credential only in memory while connected or reconnecting. Each attempt uses a fresh ticket, socket, hello and catalog. After a disconnect the client backs off from one second to 30 seconds, reattaches by session ID and refreshes history without remounting GPUI. An authorization failure ends retries. Reload to supply a new token. No credentials or drafts are stored across page reloads.

## Feature parity

The browser column is the proposed implementation. A platform API alone does not count as a working Desktop feature.

| Feature | Native mechanism | Browser mechanism | Status |
| --- | --- | --- | --- |
| Daemon, harness bridge and machine picker | Local socket, SSH or paired SDK, separate machine state link | Paired gateway, ticket upgrade, same versioned commands and events. Connect to each selected gateway, never run SSH in the tab. | The installed bundle, `jcode web`, automatic local pairing and session selection passed on loopback in Chrome. No machine picker yet. SSH-only targets need pairing. |
| Session, tools, composer, ask and queue | GPUI panels and harness updates | Same views, command IDs, drafts, streaming and reconnect handling. Validate against a second client. | Chrome passed history, drafts, text send, streaming, Stop, automatic reconnect after daemon restart and revoked-device denial. Live and persisted `read` cards passed in Chrome. Ordinary `ask` cards support explicit option selection, multi-select, submit and decline. A real `ask` was answered in Chrome and the choice reached the model fixture. Native-only approvals and custom forms are not actionable here. Free text, queue controls and nested tool receipts remain open. |
| Workspace | Sidebar, project headers, tabs and split panes | Reuse the GPUI session rows and group by the remote directory. Keep a distinct draft per session. | Chrome passed session creation in an existing project and two-way switching. One active pane, one gateway. No split or parallel active tabs. |
| PTY and terminal | `src/host/resources.rs` owns local `portable-pty` even for remote sessions. `terminal/mod.rs` feeds Handterm and discards OSC 52. | Handterm parses bytes in Wasm, optionally in a worker. A real shell needs a PTY on the selected machine with explicit authorization, bounded output, resize, cursor resume and teardown. | On Unix a separate opt-in permits a remote PTY. Chrome runs the shared Handterm engine and supports text input, colors, resize, scrolling and explicit close. No client-local PTY, session resume or native image rendering. |
| Files, folders and pickers | `workspace_files.rs` supports a session-rooted remote tree without local watch or remote search. `workspace_remotes.rs` keeps folder browsing local. | Keep remote paths on the machine. Upload selected bytes and download results. Never treat a browser filename as a host path. | Chrome navigated a nested directory and opened its UTF-8 README via `list_directory` and `read_file`. The gateway omitted a symlink and refused invalid UTF-8. Read-only, 128 KiB preview. No upload, editing or native path prompts. |
| Clipboard, images and drag | Sync GPUI reads, `arboard`, paths and image bytes | User-initiated async reads, paste and drop byte adapters, permission errors. Use browser writes for non-text content. | Web sync read returns `None`. GPUI web writes text only. |
| Voice and audio | `panel_voice.rs`, local capture, provider or command, global overlay | Capture in the tab and send a bounded WAV to the existing `transcribe_audio` endpoint. | Chrome passed denial, cancellation, local STT fixture and editable transcript insertion. No live previews or local SuperWhisper command. |
| Shortcuts, menus and windows | `application_menu.rs`, global shortcuts, detached panels and overlay | GPUI bindings in the focused document, alternative bindings for reserved keys, in-page menus, panes and dialogs. | One GPUI top-level window. No OS-wide hotkeys or background overlay. |
| macOS accessibility | Native platform semantics and OS integration | Expose focus, names, roles, actions and text through accessible DOM tied to the same UI state. Check keyboard and screen reader behavior. | Canvas pixels alone do not prove accessibility. |
| Fonts, shaping, IME and selection | Platform text systems and bundled fonts | Register licensed fonts before first layout. Compare Unicode input, emoji, CJK, bidi, wrapping, hit tests and scale factors. | Chrome showed Latin, Chinese, Cyrillic and emoji after enabling Canvas fallback. The input mirror follows accepted sends and focus changes. Mobile IME, bidi and full font coverage are unverified. |
| Images and GPU | Native renderer, `image_cache.rs`, inline images, terminal images and SVG | Decode bounded bytes, feed shared image views, exercise WebGPU and WebGL2 including device failure. | Upstream backends exist. Desktop not verified. |
| Updates and credentials | Signed Sparkle updates and native storage | Versioned assets with a safe refresh after draft persistence. Pair explicitly. No keychain assumption. | GPUI web cannot store credentials. No Sparkle in a tab. |

## Delivery checks

1. **Verify the baseline.** `justrust check --locked --target wasm32-unknown-unknown -p jcode-desktop-ui` failed in `mio 1.2.2`. `cargo tree --locked --target wasm32-unknown-unknown -p jcode-desktop-ui -i mio` shows Tokio through `jcode-base` and the harness, among other paths. This is a failure of the current dependency graph, not evidence that GPUI cannot render. Capture native reference journeys before changing the pin.
2. **Port native GPUI.** Test the owned patch set against the pinned official base. Update the manifests, lockfiles and ABI fingerprint together. Run `justrust test --workspace`, `justrust clippy --workspace --all-targets`, a source build and `scripts/verify-jcode-desktop.py` launch, doctor, drive, cleanup for tools, composer and search on fresh runs. Verify reload and rollback on a matching private host. Run `../jcode/scripts/check_fork_removals.py desktop . HEAD` and the egress guard. Keep native on the old pin until these pass.
3. **Verify browser access.** Exercise the ticket with an isolated real gateway and daemon. Check wrong origin, wrong scope, expiration, replay, revocation and native Bearer compatibility. A successful upgrade alone does not prove session access. Require a versioned reply and a real session round trip.
4. **Compile shared views for Wasm.** Keep host ABI, native I/O, providers, `reqwest` blocking calls, PTY, capture and updater out of the browser graph. Adapt platform operations at their boundaries. Test the actual workspace, transcript and composer in Chrome, not a second chat app or a GPUI example.
5. **Verify each remaining row.** Use a private `JCODE_HOME`, `TMPDIR`, runtime directory and socket with `JCODE_TEST_SESSION=1`. Use `agent-browser --cdp 9333` on the dedicated profile. Compare the same fixture and actions with native and inspect the matching daemon state. Test reconnect, denial and cancellation as well as success. Record actual browser capabilities and remaining differences before shipping.
