# Official GPUI and a browser client for remote machines

Native Desktop pins GPUI 0.3.0 on `xenking/gpui:desktop-official` at `6a2277a3c0a78d2ca6b3e844aaf65402b2d8998d`. The browser catalog and its verification script were removed in the fork. The browser sections below record the earlier prototype and possible future work.

The target is a browser-only client, without a local helper. Share Desktop's views and the existing Harness protocol. Run transcription on the server. Use shortcuts while the document has focus. Treat a shell running on the selected machine as remote, not as a shell on the browser's computer. A browser tab cannot reproduce the native app's system-wide shortcuts, native background overlay, or direct access to local PTYs. The isolated Chrome prototype could pair, connect and attach a session selected in the shared machine session list.

## Native acceptance

Desktop `8acfac75` with jcode `b92e62b38` passed the full macOS workspace tests, Clippy, a source build and the private tools, composer and search journeys. Search needs the `resume-preview` fixture. Host transaction tests cover activation, rollback and ABI rejection with test roots, not a running user's replacement library. Restart the native host to change the GPUI fingerprint. Do not hot-load this UI into an older host.

### December 21 rendering update

The Desktop branch merges [official GPUI through b3503fcd](https://github.com/zed-industries/gpui/commit/b3503fcd910f715554969a4750b737d0d81e1654). Keep `desktop-retention` enabled on native targets. The fork retains its renderer across the upstream frame record change in `363a4fd9` and integrates the later event and layout fixes. A comparison build with upstream replay alone rebuilt both Workspace and Panel 202 times during one second of tool activity. With retention enabled the same test counted 42 ticker updates and zero Workspace or Panel renders. Keep the host arena handoff, list size estimates across resize and platform integrations. Both native capture paths convert the new BGRA buffer into RGBA in place before cropping or writing a PNG.

The [Desktop fork](https://github.com/1jehuang/gpui/tree/3589779e) inventory now includes five more commits. Official GPUI already orders tab stops on demand and caches glyph bounds per window. The new iOS scene delegate and touch fling changes target mobile backends. Native trackpad navigation uses the Desktop workspace. We ported `c2bb7f41` for ordinary containers. The GPUI regression counts 64 avoided child bounds queries with all 64 children still prepainted. Scrolling, prepaint listeners and the inspector retain the full calculation.

Check `workspace/remotes/panel_cache_tests.rs` for invalidation, input, resize, streaming and animation before accepting any pin.

The orb fork at `e1db851` supplies geometry without pulling GPUI 0.2 into the graph. The spike now uses the official macros, not the old overlay. Desktop uses `test-support` for native control. The manual navigation profile reports instrumented view renders instead of the removed fork's internal layout counters. GPUI also exposes synchronous host window creation, an arena bridge and placement of cached curves.

The macOS run does not cover Linux early presentation or graphics startup, X11 or Wayland input, FreeBSD, Windows or mobile. The previous fork's Linux startup environment variables have no implementation in the current backend. Do not treat those optimizations as ported or claim performance parity.

## Source baseline

The investigation used Desktop `2941de02b195bdd6765157170a233fc8414ce3db` and jcode `5b43790f44a35823bd8376e1e33917301eedaa60`. Paths below are relative to Desktop unless marked `jcode` or `GPUI`. See the [decision log](gpui-decisions.tsv).

[Official GPUI](https://github.com/zed-industries/gpui/tree/1ae15b07321a7e78673853d4676ebf3e8fe1243e) is a standalone Apache-2.0 workspace. Keep the separate bundled font and asset licenses. Its only tag at inspection was `v0.3.0` at `531fd5df` on 2026-12-09. `RELEASING.md` describes coordinated publishes via Zed Actions, not a fixed schedule or a release for every merge. Pin a commit. Do not follow the Zed monorepo's moving branch.

`gpui_platform` selects `gpui_platform_web`. Its `src/platform.rs` tries WebGPU and can retry on a fresh WebGL2 canvas. Start with `default-features = false` on the web platform dependency. The default `multithreaded` option needs nightly and a cross-origin-isolated page. Adding workers changes scheduling, not the browser sandbox. The platform starts with an empty font database. Test mixed scripts and line wrapping, including [upstream issue 474](https://github.com/zed-industries/gpui/issues/474).

### What to carry

The original extracted fork and standalone GPUI have independent roots. The fork's `UPSTREAM` records an extraction of Zed `7960b2a7c9568e90fbe0727332149e5b2a5fd57a` at `11a44c4882f32789a8292b3f0682ffa4e6b6e79e`. The [inventory](gpui-patches.tsv) contains the import and every later commit reachable from `3589779e`, including one merge. The original spike pin `be875c56` is an ancestor. Compare behavior as well as stable patch IDs.

Run in a clone of official GPUI to check the comparison. Set `inventory` to the absolute path of `docs/gpui-patches.tsv`.

```sh
git fetch https://github.com/1jehuang/gpui 3589779ef865497a475632dd6be232d6bfc1a97c
old=3589779ef865497a475632dd6be232d6bfc1a97c
up=b3503fcd910f715554969a4750b737d0d81e1654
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

### Browser prototype

The former standalone `web` package rendered the shared machine session list. It was reverted in [4c3a6cc5d](https://github.com/xenking/jcode-desktop/commit/4c3a6cc5d). Native acceptance does not cover a browser build. If the prototype returns, verify pairing and selection against an isolated daemon with a separate session observer.

## Feature parity

The browser column is the proposed implementation. A platform API alone does not count as a working Desktop feature.

| Feature | Native mechanism | Browser mechanism | Status |
| --- | --- | --- | --- |
| Daemon, harness bridge and machine picker | Local socket, SSH or paired SDK, separate machine state link | Paired gateway, ticket upgrade, same versioned commands and events. Connect to each selected gateway, never run SSH in the tab. | Chrome transport and selecting a session on one paired machine passed on loopback. No machine picker yet. SSH-only targets need pairing. |
| Session, tools, composer, ask and queue | GPUI panels and harness updates | Same views, command IDs, drafts, streaming and reconnect handling. Validate against a second client. | Full workspace Wasm graph still blocked. The shared session catalog is separate. |
| PTY and terminal | `src/host/resources.rs` owns local `portable-pty` even for remote sessions. `terminal/mod.rs` feeds Handterm and discards OSC 52. | Handterm parses bytes in Wasm, optionally in a worker. A real shell needs a PTY on the selected machine with explicit authorization, bounded output, resize, cursor resume and teardown. | No client-local PTY. Remote execution is a separate capability. |
| Files, folders and pickers | `workspace_files.rs` supports a session-rooted remote tree without local watch or remote search. `workspace_remotes.rs` keeps folder browsing local. | Keep remote paths on the machine. Upload selected bytes and download results. Never treat a browser filename as a host path. | GPUI web path prompts return errors. Reveal and open-with-system do nothing. |
| Clipboard, images and drag | Sync GPUI reads, `arboard`, paths and image bytes | User-initiated async reads, paste and drop byte adapters, permission errors. Use browser writes for non-text content. | Web sync read returns `None`. GPUI web writes text only. |
| Voice and audio | `panel_voice.rs`, local capture, provider or command, global overlay | Request the microphone in the tab, encode audio off the UI thread and send it to the selected server for recognition. Cancel capture and pending responses together. Keep provider keys off the page. | Check `transcribe_v1`, then send `TranscribeAudio` with at most 10 MiB of WAV per `jcode-harness-api/src/requests.rs`. This does not stream previews. No local SuperWhisper command. |
| Shortcuts, menus and windows | `application_menu.rs`, global shortcuts, detached panels and overlay | GPUI bindings in the focused document, alternative bindings for reserved keys, in-page menus, panes and dialogs. | One GPUI top-level window. No OS-wide hotkeys or background overlay. |
| macOS accessibility | Native platform semantics and OS integration | Expose focus, names, roles, actions and text through accessible DOM tied to the same UI state. Check keyboard and screen reader behavior. | Canvas pixels alone do not prove accessibility. |
| Fonts, shaping, IME and selection | Platform text systems and bundled fonts | Register licensed fonts before first layout. Compare Unicode input, emoji, CJK, bidi, wrapping, hit tests and scale factors. | Needs visual and input checks. |
| Images and GPU | Native renderer, `image_cache.rs`, inline images, terminal images and SVG | Decode bounded bytes, feed shared image views, exercise WebGPU and WebGL2 including device failure. | Upstream backends exist. Desktop not verified. |
| Updates and credentials | Signed Sparkle updates and native storage | Versioned assets with a safe refresh after draft persistence. Pair explicitly. No keychain assumption. | GPUI web cannot store credentials. No Sparkle in a tab. |

## Delivery checks

1. **Verify the baseline.** `justrust check --locked --target wasm32-unknown-unknown -p jcode-desktop-ui` failed in `mio 1.2.2`. `cargo tree --locked --target wasm32-unknown-unknown -p jcode-desktop-ui -i mio` shows Tokio through `jcode-base` and the harness, among other paths. This is a failure of the current dependency graph, not evidence that GPUI cannot render. Capture native reference journeys before changing the pin.
2. **Port native GPUI.** Test the owned patch set against the pinned official base. Update the manifests, lockfiles and ABI fingerprint together. Run `justrust test --workspace`, `justrust clippy --workspace --all-targets`, a source build and `scripts/verify-jcode-desktop.py` launch, doctor, drive, cleanup for tools, composer and search on fresh runs. Verify reload and rollback on a matching private host. Run `../jcode/scripts/check_fork_removals.py desktop . HEAD` and the egress guard. Keep native on the old pin until these pass.
3. **Verify browser access.** Exercise the ticket with an isolated real gateway and daemon. Check wrong origin, wrong scope, expiration, replay, revocation and native Bearer compatibility. A successful upgrade alone does not prove session access. Require a versioned reply and a real session round trip.
4. **Compile shared views for Wasm.** Keep host ABI, native I/O, providers, `reqwest` blocking calls, PTY, capture and updater out of the browser graph. Adapt platform operations at their boundaries. Test the actual workspace, transcript and composer in Chrome, not a second chat app or a GPUI example.
5. **Verify each remaining row.** Use a private `JCODE_HOME`, `TMPDIR`, runtime directory and socket with `JCODE_TEST_SESSION=1`. Use `agent-browser --cdp 9333` on the dedicated profile. Compare the same fixture and actions with native and inspect the matching daemon state. Test reconnect, denial and cancellation as well as success. Record actual browser capabilities and remaining differences before shipping.
