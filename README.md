# Jcode Desktop (xenking fork)

This is my personal fork of the upstream Jcode Desktop app. I follow upstream and keep only what I use.

## What this fork changes

- [Machine workspaces](docs/FORK_LEDGER.md) group sessions by their paired machine in one window.
- The [dictation backend picker](docs/voice-backends.md) includes Soniox and a SuperWhisper bridge.
- Native ask and [applet cards](docs/applet-api.md) support interaction directly in the chat.
- In-app updates use the [xenking release channel](docs/FORK_UPDATES.md).

## Build from source

Clone [xenking/jcode](https://github.com/xenking/jcode) and this repository as siblings named `jcode` and `jcode-desktop`. From `jcode-desktop`, run:

```sh
# On macOS, select Xcode with the Metal toolchain installed.
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
justrust build -p jcode-desktop
```

[MIT License](LICENSE). Copyright (c) 2026 Jeremy Huang.
